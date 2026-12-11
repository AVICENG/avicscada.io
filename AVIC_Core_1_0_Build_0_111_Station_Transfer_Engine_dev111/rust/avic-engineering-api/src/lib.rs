//! Authenticated HTTP surface for the AVIC Engineering Tree and scoped security managers.
//!
//! This crate deliberately provides a router, not a public network listener.
//! A trusted host must authenticate the user and inject EngineeringPrincipal
//! into request extensions before this router runs. For every mutation, it
//! must also validate the session-bound CSRF token and Origin, then inject
//! EngineeringCsrfValidated. Requests without these host assertions are
//! rejected. No Supervisor/Station Runtime IPC credential
//! is accepted as a Workbench user identity.
//!
//! The router is same-origin by default (no permissive CORS layer), returns
//! configuration-only Tree DTOs, applies bounded query sizes/concurrency and
//! performs synchronous filesystem reads on Tokio's blocking pool.

use avic_engineering_core::{
    durable_project_store::DurableProjectStoreError,
    engineering_tree_service::{EngineeringTreeReadError, EngineeringTreeReadService},
    station_model::{
        DiscoveryObservation, DriverInstance, DriverManifest, NetworkConfiguration, NetworkKind,
        Point,
    },
    transactional_engineering_store::TransactionalEngineeringStore,
    tree_api::{TreeError, TreeNode, TreePage, TreeQuery, DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE},
    BlockTypeRegistry,
};
use avic_security_core::{
    identity_store::{IdentityStoreError, RoleAssignment},
    role_management::{ProjectUserSummary, RoleManagementError, RoleManagementService},
};
use avic_system_runtime::{
    station_control_service::{StationRuntimeControlClient, MAX_POINT_SNAPSHOT_PAGE},
    station_runtime::{PointQuality, StationRuntimeState},
    station_runtime_node::StationRuntimeNode,
};
use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::{header, HeaderName, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, patch, post},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::{sync::Semaphore, task, time};

const WORKBENCH_HTML: &str = include_str!("../ui/workbench.html");

async fn workbench() -> Html<&'static str> {
    Html(WORKBENCH_HTML)
}

const MAX_QUERY_TEXT_BYTES: usize = 256;
const MAX_NODE_ID_BYTES: usize = 512;
const MAX_CONCURRENT_READS: usize = 64;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const TREE_READ_SCOPE: &str = "engineering.tree.read";
const RUNTIME_READ_SCOPE: &str = "engineering.runtime.read";
const DRIVER_READ_SCOPE: &str = "engineering.driver.read";
const DISCOVERY_READ_SCOPE: &str = "engineering.discovery.read";
const MAX_RUNTIME_POINT_IDS: usize = MAX_POINT_SNAPSHOT_PAGE;
const MAX_REGISTERED_RUNTIME_STATIONS: usize = 4_096;

/// Trusted identity injected by the host's real user-authentication middleware.
///
/// Never construct this value from client-supplied headers, query parameters,
/// cookies or JSON. The host must validate its signed session/token first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineeringPrincipal {
    pub subject: String,
    pub scopes: BTreeSet<String>,
    /// Project-level grants; `*` is reserved for an explicitly granted global administrator.
    pub project_ids: BTreeSet<String>,
}

impl EngineeringPrincipal {
    pub fn new(
        subject: impl Into<String>,
        scopes: impl IntoIterator<Item = String>,
        project_ids: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            subject: subject.into(),
            scopes: scopes.into_iter().collect(),
            project_ids: project_ids.into_iter().collect(),
        }
    }

    fn can_read_project(&self, project_id: &str) -> bool {
        self.project_ids.contains("*") || self.project_ids.contains(project_id)
    }
}

/// Host assertion that the request passed the configured CSRF validation.
/// The HTTP host must validate the session-bound CSRF token and Origin before
/// inserting this marker; browser input cannot create request extensions.
#[derive(Clone, Debug)]
pub struct EngineeringCsrfValidated(());

impl EngineeringCsrfValidated {
    /// Construct only after successful host-side CSRF validation.
    pub fn from_verified_host() -> Self {
        Self(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RuntimeStationKey {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
}

#[derive(Clone)]
struct RuntimeStationEntry {
    client: StationRuntimeControlClient,
    expected_generation: Option<u64>,
}

#[derive(Clone, Default)]
pub struct RuntimeStationRegistry {
    clients: Arc<RwLock<BTreeMap<RuntimeStationKey, RuntimeStationEntry>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeRegistryError {
    InvalidKey,
    DuplicateStation,
    CapacityExceeded,
    Poisoned,
}

impl RuntimeStationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &self,
        key: RuntimeStationKey,
        expected_generation: u64,
        client: StationRuntimeControlClient,
    ) -> Result<(), RuntimeRegistryError> {
        if [
            key.project_id.as_str(),
            key.application_id.as_str(),
            key.station_id.as_str(),
        ]
        .iter()
        .any(|value| {
            value.trim().is_empty()
                || value.len() > MAX_NODE_ID_BYTES
                || value.bytes().any(|byte| byte.is_ascii_control())
        }) {
            return Err(RuntimeRegistryError::InvalidKey);
        }
        let mut clients = self
            .clients
            .write()
            .map_err(|_| RuntimeRegistryError::Poisoned)?;
        if clients.contains_key(&key) {
            return Err(RuntimeRegistryError::DuplicateStation);
        }
        if clients.len() >= MAX_REGISTERED_RUNTIME_STATIONS {
            return Err(RuntimeRegistryError::CapacityExceeded);
        }
        clients.insert(
            key,
            RuntimeStationEntry {
                client,
                expected_generation: Some(expected_generation),
            },
        );
        Ok(())
    }

    pub fn unregister(&self, key: &RuntimeStationKey) -> Result<bool, RuntimeRegistryError> {
        let mut clients = self
            .clients
            .write()
            .map_err(|_| RuntimeRegistryError::Poisoned)?;
        Ok(clients.remove(key).is_some())
    }

    fn get(
        &self,
        key: &RuntimeStationKey,
    ) -> Result<Option<RuntimeStationEntry>, RuntimeRegistryError> {
        let clients = self
            .clients
            .read()
            .map_err(|_| RuntimeRegistryError::Poisoned)?;
        Ok(clients.get(key).cloned())
    }

    fn from_map(clients: BTreeMap<RuntimeStationKey, StationRuntimeControlClient>) -> Self {
        Self {
            clients: Arc::new(RwLock::new(
                clients
                    .into_iter()
                    .map(|(key, client)| {
                        (
                            key,
                            RuntimeStationEntry {
                                client,
                                expected_generation: None,
                            },
                        )
                    })
                    .collect(),
            )),
        }
    }
}

/// Owns one started Station Runtime Node and its live-tree registration.
/// Registration is published only after the Node is running. Shutdown and Drop
/// remove the registry handle before stopping the Runtime owner.
pub struct RegisteredStationRuntimeNode {
    registry: RuntimeStationRegistry,
    key: RuntimeStationKey,
    node: Option<StationRuntimeNode>,
}

#[derive(Debug)]
pub enum RuntimeNodeRegistrationError {
    IdentityMismatch,
    ClientUnavailable(io::Error),
    Registry(RuntimeRegistryError),
}

impl RegisteredStationRuntimeNode {
    pub fn register(
        registry: RuntimeStationRegistry,
        key: RuntimeStationKey,
        node: StationRuntimeNode,
    ) -> Result<Self, RuntimeNodeRegistrationError> {
        let identity = node.deployment_identity();
        if identity.project_id() != key.project_id || identity.station_id() != key.station_id {
            return Err(RuntimeNodeRegistrationError::IdentityMismatch);
        }
        let client = node
            .control_client()
            .map_err(RuntimeNodeRegistrationError::ClientUnavailable)?;
        registry
            .register(key.clone(), identity.generation(), client)
            .map_err(RuntimeNodeRegistrationError::Registry)?;
        Ok(Self {
            registry,
            key,
            node: Some(node),
        })
    }

    pub fn shutdown(mut self) -> io::Result<()> {
        let unregister = self.registry.unregister(&self.key);
        let shutdown = self
            .node
            .take()
            .map(StationRuntimeNode::shutdown)
            .unwrap_or(Ok(()));
        match (unregister, shutdown) {
            (Err(_), _) => Err(io::Error::other(
                "Runtime registry could not fence Station shutdown",
            )),
            (_, Err(error)) => Err(error),
            _ => Ok(()),
        }
    }
}

impl Drop for RegisteredStationRuntimeNode {
    fn drop(&mut self) {
        // Even if the registry lock is poisoned, dropping the Node closes its
        // owner client; stale cloned handles then fail closed.
        let _ = self.registry.unregister(&self.key);
        drop(self.node.take());
    }
}

#[derive(Clone)]
struct ApiState {
    tree: Arc<EngineeringTreeReadService>,
    runtimes: RuntimeStationRegistry,
    role_management: Option<RoleManagementService>,
    read_slots: Arc<Semaphore>,
}

#[derive(Serialize)]
struct NetworkInterfaceDto {
    project_id: String,
    application_id: String,
    station_id: String,
    application_revision: u64,
    station_revision: u64,
    network_id: String,
    network_name: String,
    network_revision: u64,
    network_kind: NetworkKind,
    configuration: Option<NetworkConfiguration>,
}

#[derive(Serialize)]
struct DriverInterfaceDto {
    project_id: String,
    application_id: String,
    station_id: String,
    application_revision: u64,
    station_revision: u64,
    network_id: String,
    network_name: String,
    network_revision: u64,
    network_kind: NetworkKind,
    driver: DriverInstance,
    manifest: Option<DriverManifest>,
    points: Vec<Point>,
}

#[derive(Serialize)]
struct RuntimePointValueDto {
    value: serde_json::Value,
    quality: &'static str,
    source_timestamp_ns: Option<u64>,
    receive_timestamp_ns: u64,
    server_timestamp_ns: u64,
    source_id: String,
    generation: u64,
    sequence: u64,
    status_flags: u32,
    schema_version: u16,
}

#[derive(Serialize)]
struct RuntimePointDto {
    point_id: String,
    value: Option<RuntimePointValueDto>,
}

#[derive(Serialize)]
struct RuntimePointSnapshotDto {
    station_id: String,
    application_revision: u64,
    station_revision: u64,
    generation: Option<u64>,
    runtime_state: &'static str,
    points: Vec<RuntimePointDto>,
}

#[derive(Debug)]
enum ApiError {
    Unauthorized,
    Forbidden,
    BadRequest(&'static str),
    NotFound,
    Conflict,
    Unavailable,
    Internal,
}

#[derive(Serialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    message: &'static str,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Authentication required",
            ),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "forbidden",
                "Insufficient permission",
            ),
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, "bad_request", message),
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                "not_found",
                "Requested engineering object was not found",
            ),
            Self::Conflict => (
                StatusCode::CONFLICT,
                "revision_conflict",
                "Engineering configuration is inconsistent or stale",
            ),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "temporarily_unavailable",
                "Engineering read capacity is unavailable",
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "Engineering API could not complete the request",
            ),
        };
        (
            status,
            Json(ErrorEnvelope {
                error: ErrorBody { code, message },
            }),
        )
            .into_response()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChildrenQuery {
    parent_id: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchQuery {
    q: String,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BreadcrumbQuery {
    node_id: String,
}

/// Compose the canonical transactional store, block registry and live Runtime registry.
pub fn router_with_transactional_store_and_runtime_registry(
    store: TransactionalEngineeringStore,
    registry: BlockTypeRegistry,
    runtimes: RuntimeStationRegistry,
) -> Router {
    let tree = EngineeringTreeReadService::new_transactional(store, registry);
    router_with_runtime_registry(tree, runtimes)
}

/// Build the v1 read-only Engineering Tree router.
///
/// The parent HTTP host must put a validated EngineeringPrincipal in request
/// extensions. Tree routes require the explicit read scope. Optional role
/// mutation routes are registered only when RoleManagementService is supplied
/// and authorize against persisted Rust roles at the exact Project/Station scope.
pub fn router(tree: EngineeringTreeReadService) -> Router {
    router_with_runtime(tree, BTreeMap::new())
}

/// Build the Engineering Tree router with explicitly registered live Station
/// Runtime clients. Each key is a canonical Project/Application/Station tuple;
/// runtime values are never read from the persisted tree or Supervisor.
pub fn router_with_runtime(
    tree: EngineeringTreeReadService,
    runtimes: BTreeMap<RuntimeStationKey, StationRuntimeControlClient>,
) -> Router {
    router_with_runtime_registry(tree, RuntimeStationRegistry::from_map(runtimes))
}

/// Build the Engineering Tree router with a lifecycle-managed Runtime registry.
/// The trusted composition root registers a Station after its Runtime owner is
/// ready and unregisters it before that owner is shut down or replaced.
pub fn router_with_runtime_registry(
    tree: EngineeringTreeReadService,
    runtimes: RuntimeStationRegistry,
) -> Router {
    router_with_services(tree, runtimes, None)
}

/// Build the Engineering API with persisted identity and role-management
/// operations. The host must inject EngineeringPrincipal from a validated
/// server-side session; its subject must be the IdentityStore user ID.
pub fn router_with_role_management_service(
    tree: EngineeringTreeReadService,
    runtimes: RuntimeStationRegistry,
    role_management: RoleManagementService,
) -> Router {
    router_with_services(tree, runtimes, Some(role_management))
}

fn router_with_services(
    tree: EngineeringTreeReadService,
    runtimes: RuntimeStationRegistry,
    role_management: Option<RoleManagementService>,
) -> Router {
    let state = ApiState {
        tree: Arc::new(tree),
        runtimes,
        role_management,
        read_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_READS)),
    };

    let read_routes = Router::new()
        .route("/workbench", get(workbench))
        .route("/api/v1/projects/:project_id/tree/children", get(children))
        .route("/api/v1/projects/:project_id/tree/search", get(search))
        .route(
            "/api/v1/projects/:project_id/tree/breadcrumbs",
            get(breadcrumbs),
        )
        .route(
            "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/networks/:network_id",
            get(network_interface),
        )
        .route(
            "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/networks/:network_id/drivers/:driver_id",
            get(driver_interface),
        )
        .route(
            "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/runtime/points",
            get(runtime_points),
        )
        .route(
            "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/discovery/inbox",
            get(discovery_inbox),
        )
        .route_layer(middleware::from_fn(require_tree_read_scope));

    let (role_read_routes, role_mutation_routes) = if state.role_management.is_some() {
        let read = Router::new()
            .route(
                "/api/v1/projects/:project_id/users",
                get(list_project_users),
            )
            .route(
                "/api/v1/projects/:project_id/permissions",
                get(list_project_permissions),
            )
            .route_layer(middleware::from_fn(require_authenticated_identity));

        let mutations = Router::new()
            .route(
                "/api/v1/projects/:project_id/users/:user_id/enabled",
                patch(set_project_user_enabled),
            )
            .route(
                "/api/v1/projects/:project_id/users/:user_id/roles",
                post(assign_project_role),
            )
            .route(
                "/api/v1/projects/:project_id/users/:user_id/roles/:assignment_id",
                delete(revoke_project_role),
            )
            .route(
                "/api/v1/projects/:project_id/stations/:station_id/users/:user_id/roles",
                post(assign_station_role),
            )
            .route_layer(middleware::from_fn(require_csrf_validation))
            .route_layer(middleware::from_fn(require_authenticated_identity));
        (read, mutations)
    } else {
        (Router::new(), Router::new())
    };

    Router::new()
        .merge(read_routes)
        .merge(role_read_routes)
        .merge(role_mutation_routes)
        .with_state(state)
}

async fn require_tree_read_scope(request: Request<Body>, next: Next) -> Response {
    let principal = match request.extensions().get::<EngineeringPrincipal>() {
        Some(principal) if !principal.subject.trim().is_empty() => principal,
        _ => return secured(ApiError::Unauthorized.into_response()),
    };
    if !principal.scopes.contains(TREE_READ_SCOPE) {
        return secured(ApiError::Forbidden.into_response());
    }
    secured(next.run(request).await)
}

async fn require_authenticated_identity(request: Request<Body>, next: Next) -> Response {
    match request.extensions().get::<EngineeringPrincipal>() {
        Some(principal) if !principal.subject.trim().is_empty() => secured(next.run(request).await),
        _ => secured(ApiError::Unauthorized.into_response()),
    }
}

async fn require_csrf_validation(request: Request<Body>, next: Next) -> Response {
    if request.extensions().get::<EngineeringCsrfValidated>().is_none() {
        return secured(ApiError::Forbidden.into_response());
    }
    secured(next.run(request).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetUserEnabledRequest {
    enabled: bool,
}

async fn list_project_users(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path(project_id): Path<String>,
) -> Result<Json<Vec<ProjectUserSummary>>, ApiError> {
    validate_id(&project_id)?;
    let service = state.role_management.as_ref().ok_or(ApiError::Unavailable)?;
    let users = service.list_project_users(&principal.subject, &project_id)
        .map_err(map_role_management_error)?;
    Ok(Json(users))
}

async fn list_project_permissions(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path(project_id): Path<String>,
) -> Result<Json<Vec<avic_security_core::role_management::ProjectPermissionGrantSummary>>, ApiError> {
    validate_id(&project_id)?;
    let service = state.role_management.as_ref().ok_or(ApiError::Unavailable)?;
    let grants = service.list_project_permissions(&principal.subject, &project_id)
        .map_err(map_role_management_error)?;
    Ok(Json(grants))
}

async fn set_project_user_enabled(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, user_id)): Path<(String, String)>,
    Json(request): Json<SetUserEnabledRequest>,
) -> Result<Json<avic_security_core::identity_store::UserSummary>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&user_id)?;
    let service = state.role_management.as_ref().ok_or(ApiError::Unavailable)?;
    let user = service.set_project_user_enabled(
        &principal.subject,
        &user_id,
        &project_id,
        request.enabled,
    ).map_err(map_role_management_error)?;
    Ok(Json(user))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRoleRequest {
    role_id: String,
}

fn map_role_management_error(error: RoleManagementError) -> ApiError {
    match error {
        RoleManagementError::Denied(_) => ApiError::Forbidden,
        RoleManagementError::Store(IdentityStoreError::UserNotFound
            | IdentityStoreError::AssignmentNotFound) => ApiError::NotFound,
        RoleManagementError::Store(IdentityStoreError::AssignmentAlreadyExists) => ApiError::Conflict,
        RoleManagementError::Store(IdentityStoreError::UnknownRole) => {
            ApiError::BadRequest("Unknown role identifier")
        }
        RoleManagementError::Store(IdentityStoreError::InvalidField(_)) => {
            ApiError::BadRequest("Invalid role assignment")
        }
        RoleManagementError::Store(IdentityStoreError::UserDisabled) => ApiError::Forbidden,
        RoleManagementError::Store(_) => ApiError::Internal,
    }
}

async fn assign_project_role(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, user_id)): Path<(String, String)>,
    Json(request): Json<CreateRoleRequest>,
) -> Result<(StatusCode, Json<RoleAssignment>), ApiError> {
    validate_id(&project_id)?;
    validate_id(&user_id)?;
    let service = state.role_management.as_ref().ok_or(ApiError::Unavailable)?;
    let assignment = service.assign_project_role(
        &principal.subject,
        &user_id,
        &request.role_id,
        &project_id,
    ).map_err(map_role_management_error)?;
    Ok((StatusCode::CREATED, Json(assignment)))
}

async fn assign_station_role(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, station_id, user_id)): Path<(String, String, String)>,
    Json(request): Json<CreateRoleRequest>,
) -> Result<(StatusCode, Json<RoleAssignment>), ApiError> {
    validate_id(&project_id)?;
    validate_id(&station_id)?;
    validate_id(&user_id)?;
    let service = state.role_management.as_ref().ok_or(ApiError::Unavailable)?;
    let assignment = service.assign_station_role(
        &principal.subject,
        &user_id,
        &request.role_id,
        &project_id,
        &station_id,
    ).map_err(map_role_management_error)?;
    Ok((StatusCode::CREATED, Json(assignment)))
}

async fn revoke_project_role(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, user_id, assignment_id)): Path<(String, String, String)>,
) -> Result<StatusCode, ApiError> {
    validate_id(&project_id)?;
    validate_id(&user_id)?;
    validate_id(&assignment_id)?;
    let service = state.role_management.as_ref().ok_or(ApiError::Unavailable)?;
    service.revoke_role_in_project(
        &principal.subject,
        &user_id,
        &project_id,
        &assignment_id,
    ).map_err(map_role_management_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn secured(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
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

async fn run_read<T, F>(state: ApiState, operation: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, EngineeringTreeReadError> + Send + 'static,
{
    let permit = state
        .read_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::Unavailable)?;
    let task = task::spawn_blocking(move || {
        let _permit = permit;
        operation().map_err(map_read_error)
    });

    match time::timeout(READ_TIMEOUT, task).await {
        Ok(Ok(result)) => result,
        Ok(Err(_join_error)) => Err(ApiError::Internal),
        Err(_elapsed) => Err(ApiError::Unavailable),
    }
}

fn map_read_error(error: EngineeringTreeReadError) -> ApiError {
    match error {
        EngineeringTreeReadError::Store(DurableProjectStoreError::NotFound(_)) => {
            ApiError::NotFound
        }
        EngineeringTreeReadError::Store(
            DurableProjectStoreError::Conflict(_) | DurableProjectStoreError::StationConflict(_),
        ) => ApiError::Conflict,
        EngineeringTreeReadError::Projection(
            TreeError::UnknownNode(_)
            | TreeError::WrongProject(_)
            | TreeError::UnknownApplication(_),
        ) => ApiError::NotFound,
        EngineeringTreeReadError::Projection(
            TreeError::StaleApplicationRevision { .. } | TreeError::DuplicateStationResource(_),
        ) => ApiError::Conflict,
        EngineeringTreeReadError::Projection(TreeError::InvalidPageSize) => {
            ApiError::BadRequest("Pagination limit is outside the allowed range")
        }
        _ => ApiError::Internal,
    }
}

fn require_project_access(
    principal: &EngineeringPrincipal,
    project_id: &str,
) -> Result<(), ApiError> {
    if principal.can_read_project(project_id) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

fn validate_id(value: &str) -> Result<(), ApiError> {
    if value.trim().is_empty() || value.len() > MAX_NODE_ID_BYTES {
        return Err(ApiError::BadRequest(
            "Object identifier is missing or too long",
        ));
    }
    Ok(())
}

fn validate_limit(limit: usize) -> Result<(), ApiError> {
    if limit == 0 || limit > MAX_PAGE_SIZE {
        return Err(ApiError::BadRequest("Limit must be between 1 and 500"));
    }
    Ok(())
}

async fn children(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path(project_id): Path<String>,
    Query(query): Query<ChildrenQuery>,
) -> Result<Json<TreePage>, ApiError> {
    validate_id(&project_id)?;
    require_project_access(&principal, &project_id)?;
    validate_id(&query.parent_id)?;
    let limit = query.limit.unwrap_or(DEFAULT_PAGE_SIZE);
    validate_limit(limit)?;
    let tree_query = TreeQuery {
        parent_id: query.parent_id,
        offset: query.offset.unwrap_or(0),
        limit,
    };
    run_read(state.clone(), move || {
        state.tree.children(&project_id, &tree_query)
    })
    .await
    .map(Json)
}

async fn search(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path(project_id): Path<String>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Vec<TreeNode>>, ApiError> {
    validate_id(&project_id)?;
    require_project_access(&principal, &project_id)?;
    if query.q.trim().is_empty() || query.q.len() > MAX_QUERY_TEXT_BYTES {
        return Err(ApiError::BadRequest(
            "Search text must contain 1 to 256 bytes",
        ));
    }
    let limit = query.limit.unwrap_or(DEFAULT_PAGE_SIZE);
    validate_limit(limit)?;
    run_read(state.clone(), move || {
        state.tree.search(&project_id, &query.q, limit)
    })
    .await
    .map(Json)
}

async fn breadcrumbs(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path(project_id): Path<String>,
    Query(query): Query<BreadcrumbQuery>,
) -> Result<Json<Vec<TreeNode>>, ApiError> {
    validate_id(&project_id)?;
    require_project_access(&principal, &project_id)?;
    validate_id(&query.node_id)?;
    run_read(state.clone(), move || {
        state.tree.breadcrumbs(&project_id, &query.node_id)
    })
    .await
    .map(Json)
}


async fn network_interface(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, application_id, station_id, network_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
) -> Result<Json<NetworkInterfaceDto>, ApiError> {
    for id in [&project_id, &application_id, &station_id, &network_id] {
        validate_id(id)?;
    }
    require_project_access(&principal, &project_id)?;
    if !principal.scopes.contains(DRIVER_READ_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    let tree = state.tree.clone();
    let details = run_read(state, move || {
        tree.station_network_details(&project_id, &application_id, &station_id, &network_id)
    })
    .await?
    .ok_or(ApiError::NotFound)?;
    Ok(Json(NetworkInterfaceDto {
        project_id: details.project_id,
        application_id: details.application_id,
        station_id: details.station_id,
        application_revision: details.application_revision,
        station_revision: details.station_revision,
        network_id: details.network.id,
        network_name: details.network.name,
        network_revision: details.network.revision,
        network_kind: details.network.kind,
        configuration: details.network.configuration,
    }))
}

async fn driver_interface(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, application_id, station_id, network_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
        String,
    )>,
) -> Result<Json<DriverInterfaceDto>, ApiError> {
    for id in [
        &project_id,
        &application_id,
        &station_id,
        &network_id,
        &driver_id,
    ] {
        validate_id(id)?;
    }
    require_project_access(&principal, &project_id)?;
    if !principal.scopes.contains(DRIVER_READ_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    let tree = state.tree.clone();
    let details = run_read(state, move || {
        tree.station_driver_details(
            &project_id,
            &application_id,
            &station_id,
            &network_id,
            &driver_id,
        )
    })
    .await?
    .ok_or(ApiError::NotFound)?;
    Ok(Json(DriverInterfaceDto {
        project_id: details.project_id,
        application_id: details.application_id,
        station_id: details.station_id,
        application_revision: details.application_revision,
        station_revision: details.station_revision,
        network_id: details.network.id,
        network_name: details.network.name,
        network_revision: details.network.revision,
        network_kind: details.network.kind,
        driver: details.driver,
        manifest: details.manifest,
        points: details.points,
    }))
}

/// Read-only evidence endpoint; commissioning and matching use separate typed commands.
async fn discovery_inbox(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, application_id, station_id)): Path<(String, String, String)>,
) -> Result<Json<Vec<DiscoveryObservation>>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    require_project_access(&principal, &project_id)?;
    if !principal.scopes.contains(DISCOVERY_READ_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    run_read(state.clone(), move || {
        state
            .tree
            .station_discovery_inbox(&project_id, &application_id, &station_id)
            .and_then(|observations| {
                observations.ok_or_else(|| {
                    EngineeringTreeReadError::Projection(TreeError::UnknownNode(format!(
                        "station/{}/{}",
                        application_id, station_id
                    )))
                })
            })
    })
    .await
    .map(Json)
}

async fn runtime_points(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, application_id, station_id)): Path<(String, String, String)>,
) -> Result<Json<RuntimePointSnapshotDto>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    require_project_access(&principal, &project_id)?;
    if !principal.scopes.contains(RUNTIME_READ_SCOPE) {
        return Err(ApiError::Forbidden);
    }

    let tree = state.tree.clone();
    let catalog = run_read(state.clone(), {
        let tree = tree.clone();
        let project_id = project_id.clone();
        let application_id = application_id.clone();
        let station_id = station_id.clone();
        move || {
            tree.station_point_catalog(&project_id, &application_id, &station_id)
                .and_then(|catalog| {
                    catalog.ok_or_else(|| {
                        EngineeringTreeReadError::Projection(TreeError::UnknownNode(format!(
                            "station/{}/{}",
                            application_id, station_id
                        )))
                    })
                })
        }
    })
    .await?;

    if catalog.point_ids.len() > MAX_RUNTIME_POINT_IDS {
        return Err(ApiError::BadRequest(
            "Station has too many Points for one runtime snapshot; request paging",
        ));
    }
    let application_revision = catalog.application_revision;
    let station_revision = catalog.station_revision;
    let point_ids = catalog.point_ids;
    let key = RuntimeStationKey {
        project_id,
        application_id,
        station_id,
    };
    if point_ids.is_empty() {
        return Ok(Json(RuntimePointSnapshotDto {
            station_id: key.station_id,
            application_revision,
            station_revision,
            generation: None,
            runtime_state: "empty",
            points: Vec::new(),
        }));
    }
    let runtime = state
        .runtimes
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    let expected_generation = runtime.expected_generation;
    let runtime = runtime.client;

    let permit = state
        .read_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::Unavailable)?;
    let task = task::spawn_blocking(move || {
        let _permit = permit;
        runtime
            .point_snapshot_page(point_ids, Duration::from_secs(2))
            .map_err(|_| ApiError::Unavailable)
    });
    let snapshot = match time::timeout(READ_TIMEOUT, task).await {
        Ok(Ok(result)) => result?,
        Ok(Err(_join_error)) => return Err(ApiError::Internal),
        Err(_elapsed) => return Err(ApiError::Unavailable),
    };

    let tree = state.tree.clone();
    let current_catalog = run_read(state.clone(), {
        let tree = tree.clone();
        let project_id = key.project_id.clone();
        let application_id = key.application_id.clone();
        let station_id = key.station_id.clone();
        move || {
            tree.station_point_catalog(&project_id, &application_id, &station_id)
                .and_then(|catalog| {
                    catalog.ok_or_else(|| {
                        EngineeringTreeReadError::Projection(TreeError::UnknownNode(format!(
                            "station/{}/{}",
                            application_id, station_id
                        )))
                    })
                })
        }
    })
    .await?;
    if current_catalog.application_revision != application_revision
        || current_catalog.station_revision != station_revision
    {
        return Err(ApiError::Conflict);
    }

    if snapshot.station_id != key.station_id
        || expected_generation.is_some_and(|generation| generation != snapshot.generation)
        || snapshot
            .deployment_identity
            .as_ref()
            .is_some_and(|identity| {
                identity.project_id() != key.project_id
                    || identity.station_id() != key.station_id
                    || identity.generation() != snapshot.generation
            })
        || snapshot.points.iter().any(|entry| {
            entry
                .value
                .as_ref()
                .is_some_and(|point| point.generation != snapshot.generation)
        })
    {
        return Err(ApiError::Unavailable);
    }

    // Fence a request that cloned the previous Runtime handle immediately
    // before a Generation replacement/unregister operation.
    let active_generation = state
        .runtimes
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?
        .expected_generation;
    if active_generation != expected_generation {
        return Err(ApiError::Conflict);
    }

    let points = snapshot
        .points
        .into_iter()
        .map(|entry| RuntimePointDto {
            point_id: entry.point_id,
            value: entry.value.map(|point| RuntimePointValueDto {
                value: point.value,
                quality: match point.quality {
                    PointQuality::Good => "good",
                    PointQuality::Uncertain => "uncertain",
                    PointQuality::Bad => "bad",
                    PointQuality::CommLost => "comm_lost",
                },
                source_timestamp_ns: point.source_timestamp_ns,
                receive_timestamp_ns: point.receive_timestamp_ns,
                server_timestamp_ns: point.server_timestamp_ns,
                source_id: point.source_id,
                generation: point.generation,
                sequence: point.sequence,
                status_flags: point.status_flags,
                schema_version: point.schema_version,
            }),
        })
        .collect();
    Ok(Json(RuntimePointSnapshotDto {
        station_id: snapshot.station_id,
        application_revision,
        station_revision,
        generation: Some(snapshot.generation),
        runtime_state: match snapshot.runtime_state {
            StationRuntimeState::Prepared => "prepared",
            StationRuntimeState::Running => "running",
            StationRuntimeState::Stopped => "stopped",
            StationRuntimeState::Faulted => "faulted",
        },
        points,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use avic_engineering_core::{
        engineering_tree_service::EngineeringTreeReadService,
        project_model::{Application, ApplicationKind, ExecutionTarget, SystemProject},
        standard_logic_block_registry,
        station_model::{
            Network, NetworkConfiguration, NetworkIpConfiguration, NetworkKind, Point,
            PointAccess, PointDirection, PointOwner, PointValueType, QualitySemantics, ScalarType,
            Station, StationDomainDocument, UnitDimension,
            STATION_MODEL_SCHEMA_VERSION,
        },
        transactional_engineering_store::{
            EngineeringConfigurationSnapshot, TransactionalEngineeringStore,
        },
    };
    use avic_security_core::identity_store::IdentityStore;
    use avic_system_runtime::{
        station_control_service::{StationMonotonicClock, StationRuntimeControlService},
        station_runtime::StationRuntime,
    };
    use axum::{body::to_bytes, http::Request as HttpRequest};
    use tempfile::{tempdir, TempDir};
    use tower::ServiceExt;



    #[tokio::test]
    async fn project_user_manager_requires_persisted_user_manage_permission() {
        let (app, _root) = fixture_router_with_role_management();
        let principal = EngineeringPrincipal::new(
            "actor-1",
            Vec::<String>::new(),
            Vec::<String>::new(),
        );
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("GET")
                    .uri("/api/v1/projects/site-a/users")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn project_user_manager_rejects_missing_authenticated_identity() {
        let (app, _root) = fixture_router_with_role_management();
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .method("GET")
                    .uri("/api/v1/projects/site-a/users")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn project_permissions_endpoint_requires_security_configuration_permission() {
        let (app, _root) = fixture_router_with_role_management();
        let principal = EngineeringPrincipal::new(
            "actor-1",
            Vec::<String>::new(),
            Vec::<String>::new(),
        );
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/project-1/permissions")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn role_mutation_endpoint_rejects_missing_host_csrf_validation() {
        let (app, _root) = fixture_router_with_role_management();
        let principal = EngineeringPrincipal::new(
            "actor-1",
            Vec::<String>::new(),
            Vec::<String>::new(),
        );
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/users/target-1/roles")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"role_id":"engineer"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn role_assignment_endpoint_requires_persisted_role_assign_authority() {
        let (app, _root) = fixture_router_with_role_management();
        let principal = EngineeringPrincipal::new(
            "actor-1",
            Vec::<String>::new(),
            Vec::<String>::new(),
        );
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/users/target-1/roles")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"role_id":"engineer"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn role_assignment_endpoint_rejects_client_supplied_actor_metadata() {
        let (app, _root) = fixture_router_with_role_management();
        let principal = EngineeringPrincipal::new(
            "actor-1",
            Vec::<String>::new(),
            Vec::<String>::new(),
        );
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/users/target-1/roles")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"role_id":"engineer","assigned_by":"system_administrator"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn role_assignment_endpoint_rejects_missing_authenticated_identity() {
        let (app, _root) = fixture_router_with_role_management();
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/users/target-1/roles")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"role_id":"engineer"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn authenticated_workbench_route_serves_native_html_shell() {
        let (app, _root) = fixture_router();
        let principal = EngineeringPrincipal::new(
            "engineer-a",
            [TREE_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/workbench")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
        let html = std::str::from_utf8(&body).unwrap();
        assert!(html.contains("AVIC — Engineering Workbench"));
        assert!(html.contains("/api/v1/projects/"));
        assert!(html.contains("Инспектор"));
        assert!(html.contains("languageToggle"));
        assert!(html.contains(r#"data-dock="watch""#));
        assert!(html.contains("refreshWatch"));
        assert!(html.contains("function loadWatch"));
        assert!(html.contains("/runtime/points"));
        assert!(html.contains("source_timestamp_ns"));
        assert!(html.contains("generation"));
        assert!(html.contains(r#"data-dock="journal""#));
        assert!(html.contains("leftSplitter"));
        assert!(html.contains("dockSplitter"));
        assert!(html.contains("avic-workbench-layout"));
        assert!(html.contains("loadLayout();setupSplitters();applyLanguage();"));
        assert!(html.contains("treeCollapsed"));
        assert!(html.contains("dockCollapsed"));
        assert!(html.contains("localStorage.setItem"));
        assert!(html.contains("networkManagerAction"));
        assert!(html.contains("function showNetworkManagerPanel"));
        assert!(html.contains("/networks/"+encodeURIComponent(networkId)));
        assert!(html.contains("Configuration type"));
        assert!(html.contains("Host resource ID"));
        assert!(html.contains("BACnet/IP"));
        assert!(html.contains("BACnet MS/TP"));
        assert!(html.contains("Modbus TCP"));
        assert!(html.contains("Modbus RTU"));
        assert!(html.contains("Protocol Property Sheets"));
        assert!(html.contains("Configuration owner"));
        assert!(html.contains("Настройки принадлежат Driver Instance"));
        assert!(!html.contains("Transport Property Sheets"));
        assert!(html.contains("Network configuration read OK"));
        assert!(html.contains("Host resource inventory"));
        assert!(html.contains("function showDriverManagerPanel"));
        assert!(html.contains("data-driver-tab"));
        assert!(html.contains("Property Sheet"));
        assert!(html.contains("driver.protocol_configuration"));
        assert!(html.contains("hasProtocolConfig"));
        assert!(html.contains("Station v2 configuration not returned by API"));
        assert!(html.contains("Explicitly Unconfigured"));
        assert!(html.contains("Typed Station v2 configuration"));
        assert!(html.contains("Typed BACnet MS/TP settings are not implemented in Station v2"));
        assert!(html.contains("Typed Modbus RTU settings and serial lease configuration are not implemented"));
        assert!(!html.contains("local_device_instance"));
        assert!(!html.contains("retry_backoff"));
        assert!(!html.contains(r#";\n  const cfg"#));
        assert!(html.contains("Supervisor / Worker Diagnostics"));
        assert!(html.contains("driver-open-devices"));
        assert!(html.contains("driver-open-points"));
        assert!(html.contains("production Runtime Host ещё не подключил durable Discovery sink"));
    }

    fn fixture_tree() -> (EngineeringTreeReadService, TempDir) {
        let root = tempdir().unwrap();
        let registry = standard_logic_block_registry().unwrap();
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![Application {
                id: "scada-app".into(),
                name: "SCADA".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::ScadaHost {
                    host_id: "host-a".into(),
                },
                revision: 1,
                graph: Default::default(),
                pages: vec![],
            }],
        };
        let store = TransactionalEngineeringStore::open(root.path()).unwrap();
        let snapshot = EngineeringConfigurationSnapshot {
            project,
            stations: vec![StationDomainDocument {
                schema_version: STATION_MODEL_SCHEMA_VERSION,
                project_id: "site-a".into(),
                application_id: "scada-app".into(),
                application_revision: 1,
                revision: 1,
                driver_catalog: vec![],
                stations: vec![Station {
                    id: "station-a".into(),
                    name: "Main Station".into(),
                    revision: 1,
                    networks: vec![Network {
                        id: "network-a".into(),
                        name: "BACnet IP".into(),
                        revision: 7,
                        kind: NetworkKind::Ip,
                        configuration: Some(NetworkConfiguration::Ip(NetworkIpConfiguration {
                            adapter_id: Some("adapter-host-a".into()),
                        })),
                        drivers: vec![],
                    }],
                    points: vec![Point {
                        id: "space.temp".into(),
                        name: "Space Temperature".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::F64,
                            dimension: UnitDimension::Temperature,
                            unit_code: "degC".into(),
                        },
                        direction: PointDirection::Input,
                        access: PointAccess::ReadOnly,
                        owner: PointOwner::Virtual,
                        quality_semantics: QualitySemantics::NotProvidedBySource,
                    }],
                }],
                discovery_inbox: vec![],
            }],
            bindings: vec![],
        };
        store
            .commit("test-initial", None, &snapshot, "test-engineer", &registry)
            .unwrap();
        let service = EngineeringTreeReadService::new_transactional(store, registry);
        (service, root)
    }

    fn fixture_router() -> (Router, TempDir) {
        let (tree, root) = fixture_tree();
        (router(tree), root)
    }

    fn fixture_router_with_role_management() -> (Router, TempDir) {
        let (tree, root) = fixture_tree();
        let identity = IdentityStore::open(
            root.path().join("identity").join("identity.json"),
        ).unwrap();
        identity.create_user(
            "actor-1",
            "actor.one",
            "Actor One",
            "IndustrialPassword2026!",
            "2026-12-11T00:00:00Z",
        ).unwrap();
        let role_management = RoleManagementService::new(identity);
        (
            router_with_role_management_service(tree, RuntimeStationRegistry::new(), role_management),
            root,
        )
    }

    fn authorized(router: Router) -> Router {
        let principal = EngineeringPrincipal::new(
            "test-engineer",
            [TREE_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        router.layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
    }

    #[tokio::test]
    async fn unauthenticated_request_is_rejected_before_tree_access() {
        let (app, _root) = fixture_router();
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/tree/children?parent_id=project%2Fsite-a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn authenticated_engineer_can_read_real_persisted_tree_children() {
        let (app, _root) = fixture_router();
        let response = authorized(app)
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/tree/children?parent_id=project%2Fsite-a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let page: TreePage = serde_json::from_slice(&body).unwrap();
        assert_eq!(page.parent_id, "project/site-a");
        assert_eq!(page.total, 1);
        assert_eq!(page.nodes[0].display_name, "Applications");
    }

    #[tokio::test]
    async fn authenticated_identity_without_tree_scope_is_forbidden() {
        let principal =
            EngineeringPrincipal::new("viewer", ["profile.read".to_owned()], ["site-a".to_owned()]);
        let (app, _root) = fixture_router();
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/tree/children?parent_id=project%2Fsite-a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn tree_read_scope_does_not_grant_access_to_another_project() {
        let principal = EngineeringPrincipal::new(
            "engineer-b",
            [TREE_READ_SCOPE.to_owned()],
            ["different-project".to_owned()],
        );
        let (app, _root) = fixture_router();
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/tree/children?parent_id=project%2Fsite-a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn runtime_point_overlay_requires_its_own_explicit_scope() {
        let (app, _root) = fixture_router();
        let principal = EngineeringPrincipal::new(
            "viewer",
            [TREE_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/runtime/points")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }


    #[tokio::test]
    async fn network_interface_returns_persisted_typed_configuration() {
        let (app, _root) = fixture_router();
        let principal = EngineeringPrincipal::new(
            "engineer-a",
            [TREE_READ_SCOPE.to_owned(), DRIVER_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/networks/network-a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["network_id"], "network-a");
        assert_eq!(value["network_revision"], 7);
        assert_eq!(value["network_kind"], "ip");
        assert_eq!(value["configuration"]["kind"], "ip");
        assert_eq!(
            value["configuration"]["settings"]["adapter_id"],
            "adapter-host-a"
        );
        assert_eq!(value["station_revision"], 1);
    }

    #[tokio::test]
    async fn network_interface_requires_driver_read_scope() {
        let (app, _root) = fixture_router();
        let principal = EngineeringPrincipal::new(
            "engineer-a",
            [TREE_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/networks/network-a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn driver_interface_requires_its_explicit_read_scope() {
        let (app, _root) = fixture_router();
        let principal = EngineeringPrincipal::new(
            "engineer-a",
            [TREE_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/networks/network-a/drivers/driver-a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn runtime_overlay_returns_generation_and_preserves_missing_point_value() {
        let root = tempdir().unwrap();
        let registry = standard_logic_block_registry().unwrap();
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![Application {
                id: "scada-app".into(),
                name: "SCADA".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::ScadaHost {
                    host_id: "host-a".into(),
                },
                revision: 1,
                graph: Default::default(),
                pages: vec![],
            }],
        };
        let store = TransactionalEngineeringStore::open(root.path()).unwrap();
        store
            .commit(
                "runtime-overlay-test",
                None,
                &EngineeringConfigurationSnapshot {
                    project,
                    stations: vec![StationDomainDocument {
                        schema_version: STATION_MODEL_SCHEMA_VERSION,
                        project_id: "site-a".into(),
                        application_id: "scada-app".into(),
                        application_revision: 1,
                        revision: 1,
                        driver_catalog: vec![],
                        stations: vec![Station {
                            id: "station-a".into(),
                            name: "Main Station".into(),
                            revision: 1,
                            networks: vec![],
                            points: vec![Point {
                                id: "space.temp".into(),
                                name: "Space Temperature".into(),
                                revision: 1,
                                value_type: PointValueType {
                                    scalar: ScalarType::F64,
                                    dimension: UnitDimension::Temperature,
                                    unit_code: "degC".into(),
                                },
                                direction: PointDirection::Input,
                                access: PointAccess::ReadOnly,
                                owner: PointOwner::Virtual,
                                quality_semantics: QualitySemantics::NotProvidedBySource,
                            }],
                        }],
                        discovery_inbox: vec![],
                    }],
                    bindings: vec![],
                },
                "test-engineer",
                &registry,
            )
            .unwrap();
        let tree = EngineeringTreeReadService::new_transactional(store, registry);
        let mut runtime = StationRuntime::new("station-a", 7).unwrap();
        runtime.start().unwrap();
        let runtime =
            StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
        let client = runtime.client();
        let key = RuntimeStationKey {
            project_id: "site-a".into(),
            application_id: "scada-app".into(),
            station_id: "station-a".into(),
        };
        let runtimes = RuntimeStationRegistry::new();
        runtimes.register(key.clone(), 7, client).unwrap();
        assert_eq!(
            runtimes.register(key.clone(), 7, runtime.client()),
            Err(RuntimeRegistryError::DuplicateStation)
        );
        let app = router_with_runtime_registry(tree.clone(), runtimes.clone());
        let principal = EngineeringPrincipal::new(
            "test-engineer",
            [TREE_READ_SCOPE.to_owned(), RUNTIME_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
            .layer(Extension(EngineeringCsrfValidated::from_verified_host()))
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/runtime/points")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let snapshot: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(snapshot["station_id"], "station-a");
        assert_eq!(snapshot["application_revision"], 1);
        assert_eq!(snapshot["station_revision"], 1);
        assert_eq!(snapshot["generation"], 7);
        assert_eq!(snapshot["runtime_state"], "running");
        assert_eq!(snapshot["points"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["points"][0]["point_id"], "space.temp");
        assert!(snapshot["points"][0]["value"].is_null());

        // A stale Runtime handle from a previous Deployment Generation must
        // not be published as the current live overlay.
        assert_eq!(runtimes.unregister(&key), Ok(true));
        runtimes.register(key.clone(), 8, runtime.client()).unwrap();
        let stale_response = router_with_runtime_registry(tree, runtimes.clone())
            .layer(Extension(EngineeringPrincipal::new(
                "test-engineer",
                [TREE_READ_SCOPE.to_owned(), RUNTIME_READ_SCOPE.to_owned()],
                ["site-a".to_owned()],
            )))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/runtime/points")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale_response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(runtimes.unregister(&key), Ok(true));
        assert_eq!(runtimes.unregister(&key), Ok(false));
        runtime.shutdown().unwrap();
    }

    #[tokio::test]
    async fn discovery_inbox_requires_explicit_scope_and_returns_only_station_observations() {
        let (app, _root) = fixture_router();
        let response = app
            .layer(Extension(EngineeringPrincipal::new(
                "viewer",
                [TREE_READ_SCOPE.to_owned()],
                ["site-a".to_owned()],
            )))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/discovery/inbox")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let (app, _root) = fixture_router();
        let response = app
            .layer(Extension(EngineeringPrincipal::new(
                "discovery-reader",
                [TREE_READ_SCOPE.to_owned(), DISCOVERY_READ_SCOPE.to_owned()],
                ["site-a".to_owned()],
            )))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/discovery/inbox")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let observations: Vec<DiscoveryObservation> = serde_json::from_slice(&body).unwrap();
        assert!(observations.is_empty());
    }

    #[tokio::test]
    async fn invalid_pagination_is_rejected_at_http_boundary() {
        let (app, _root) = fixture_router();
        let response = authorized(app)
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/tree/children?parent_id=project%2Fsite-a&limit=501")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

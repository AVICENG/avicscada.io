//! Authenticated Engineering HTTP surface for the AVIC Tree and scoped discovery commands.
//!
//! This crate deliberately provides a router, not a public network listener.
//! A trusted host must authenticate the user and inject EngineeringPrincipal
//! into request extensions before this router runs. Requests without that
//! trusted identity are rejected. No Supervisor/Station Runtime IPC credential
//! is accepted as a Workbench user identity.
//!
//! The router is same-origin by default (no permissive CORS layer), returns
//! configuration-only Tree DTOs, applies bounded query sizes/concurrency and
//! performs synchronous filesystem reads on Tokio's blocking pool.

use avic_engineering_core::{
    bacnet_event_log_import::EventLogRecord,
    bacnet_manager_contract::{
        bacnet_schedule_reference_property_asn_types,
        infer_bacnet_schedule_value_kind_with_references,
        niagara_point_manager_parity::{
            html5_to_types as niagara_point_learn_types, LearnTargetType, PointLearnCandidate,
        },
        BacnetChangeDeviceIdsRequest, BacnetScheduleValueKind as InferredBacnetScheduleValueKind,
        BacnetTimeSyncRequest, BacnetWhoHasRequest,
    },
    bacnet_ows_event_queries::{
        BacnetOwsEventQueryKind, BacnetOwsEventQueryPlan, BacnetOwsEventQueryResult,
    },
    bacnet_schedule_import::{
        normalize_schedule_primitive_value, schedule_value_matches_component,
        BacnetCalendarImportAccumulator, BacnetScheduleComponentKind,
        BacnetScheduleDetailsAccumulator, BacnetScheduleImportBinding,
        BacnetSchedulePrimitiveValue,
    },
    durable_project_store::DurableProjectStoreError,
    engineering_tree_service::{EngineeringTreeReadError, EngineeringTreeReadService},
    station_file_resource::{StationFileResource, StationFileResourceStore},
    station_model::{
        bacnet_device_instance_from_protocol_address, BacnetCalendar, BacnetCalendarOrigin,
        BacnetProxyExt, BacnetSchedule, BacnetScheduleOrigin, BacnetScheduleValueKind,
        DiscoveryObservation, DriverInstance, DriverManifest, NetworkKind, Point, PointAccess,
        PointOwner, PointValueType, QualitySemantics, ScalarType, UnitDimension,
    },
    transactional_engineering_store::{
        BacnetScheduleCalendarAcceptanceBatch, DiscoveredDeviceAcceptance, DiscoveryInboxBatch,
        PhysicalPointAcceptanceBatch, PhysicalPointCandidate, TransactionalEngineeringStore,
    },
    tree_api::{TreeError, TreeNode, TreePage, TreeQuery, DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE},
    BlockTypeRegistry,
};
use avic_system_runtime::{
    history_archive::{HistoryArchiveFileStore, HistoryArchiveRecord},
    host_control::{HOST_CONTROL_CONTRACT, HOST_CONTROL_MUTATION_VERSION, HOST_CONTROL_VERSION},
    host_control_runtime::HostControlRequestClient,
    station_control_service::{
        StationDataPlaneError, StationRuntimeControlClient, MAX_POINT_SNAPSHOT_PAGE,
    },
    station_runtime::{PointQuality, StationRuntimeState},
    station_runtime_node::StationRuntimeNode,
};
use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::{header, HeaderName, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::{self, Read},
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};
use std::{
    fs::{self, File},
    io::{Seek, SeekFrom, Write},
};
use tokio::{sync::Semaphore, task, time};

const MAX_QUERY_TEXT_BYTES: usize = 256;
const MAX_NODE_ID_BYTES: usize = 512;
const MAX_CONCURRENT_READS: usize = 64;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const TREE_READ_SCOPE: &str = "engineering.tree.read";
const RUNTIME_READ_SCOPE: &str = "engineering.runtime.read";
const DRIVER_READ_SCOPE: &str = "engineering.driver.read";
const DRIVER_CONFIGURE_SCOPE: &str = "engineering.driver.configure";
const BACNET_TIME_SYNC_SCOPE: &str = "bacnet.time_sync";
const BACNET_CHANGE_DEVICE_ID_SCOPE: &str = "bacnet.change_device_id";
const HISTORY_CONFIGURE_SCOPE: &str = "engineering.history.configure";
const STATION_FILE_READ_SCOPE: &str = "station.file.read";
const POINT_WRITE_SCOPE: &str = "point.write";
const MAX_RUNTIME_POINT_IDS: usize = MAX_POINT_SNAPSHOT_PAGE;
const MAX_REGISTERED_RUNTIME_STATIONS: usize = 4_096;

/// Trusted identity injected by the host's real user-authentication middleware.
///
/// Never construct this value from client-supplied headers, query parameters,
/// cookies or JSON. The host must validate its signed session/token first.
#[derive(Clone, PartialEq, Eq)]
pub struct EngineeringPrincipal {
    pub subject: String,
    pub scopes: BTreeSet<String>,
    /// Installation-level grants; `*` is reserved for an explicit global administrator.
    pub installation_ids: BTreeSet<String>,
    /// Project-level grants; `*` is reserved for an explicitly granted global administrator.
    pub project_ids: BTreeSet<String>,
    /// Exact (Project ID, Station ID) grants. Station IDs are never global by themselves.
    pub station_grants: BTreeSet<(String, String)>,
    /// When present, authorization is evaluated against persisted role grants
    /// at the exact resource scope. Legacy constructors remain for trusted
    /// test/deployment adapters and are not used by the persistent authenticator.
    scoped_identity: Option<avic_security_core::identity_store::ScopedPrincipal>,
    /// Opaque Core bearer token retained only from trusted host authentication middleware.
    session_token: Option<String>,
}

impl std::fmt::Debug for EngineeringPrincipal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EngineeringPrincipal")
            .field("subject", &self.subject)
            .field("scopes", &self.scopes)
            .field("installation_ids", &self.installation_ids)
            .field("project_ids", &self.project_ids)
            .field("station_grants", &self.station_grants)
            .field("session_authenticated", &self.session_token.is_some())
            .finish()
    }
}

impl EngineeringPrincipal {
    /// Backward-compatible constructor for project-scoped principals.
    pub fn new(
        subject: impl Into<String>,
        scopes: impl IntoIterator<Item = String>,
        project_ids: impl IntoIterator<Item = String>,
    ) -> Self {
        Self::new_scoped(
            subject,
            scopes,
            Vec::<String>::new(),
            project_ids,
            Vec::new(),
        )
    }

    pub fn new_scoped(
        subject: impl Into<String>,
        scopes: impl IntoIterator<Item = String>,
        installation_ids: impl IntoIterator<Item = String>,
        project_ids: impl IntoIterator<Item = String>,
        station_grants: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        Self {
            subject: subject.into(),
            scopes: scopes.into_iter().collect(),
            installation_ids: installation_ids.into_iter().collect(),
            project_ids: project_ids.into_iter().collect(),
            station_grants: station_grants.into_iter().collect(),
            scoped_identity: None,
            session_token: None,
        }
    }

    /// Build an API identity from persisted IdentityStore assignments.
    /// The coarse scope set is only a route-level capability hint; resource
    /// authorization must still call the exact scoped check below.
    /// Build an API identity from persisted IdentityStore assignments.
    /// The current API has legacy route-level permission gates that do not all
    /// carry installation/project/station context. Do not project persisted
    /// grants into those global gates: keep them empty until each route uses
    /// an exact scoped authorization check. BACnet WriteProperty uses the
    /// exact Station check in can_write_point_at().
    pub fn from_scoped_identity_principal(
        principal: avic_security_core::identity_store::ScopedPrincipal,
    ) -> Self {
        Self {
            subject: principal.user_id.clone(),
            scopes: BTreeSet::new(),
            installation_ids: BTreeSet::new(),
            project_ids: BTreeSet::new(),
            station_grants: BTreeSet::new(),
            scoped_identity: Some(principal),
            session_token: None,
        }
    }

    /// Construct an API principal only after the trusted HTTP host has validated
    /// the bearer session against IdentityStore. The token is forwarded to Runtime
    /// Host for independent validation; it is never read from request JSON.
    pub fn from_authenticated_session(
        token: impl Into<String>,
        principal: avic_security_core::identity_store::ScopedPrincipal,
    ) -> Result<Self, &'static str> {
        let token = token.into();
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("authenticated_session_token_invalid");
        }
        let mut identity = Self::from_scoped_identity_principal(principal);
        identity.session_token = Some(token);
        Ok(identity)
    }

    fn can_write_point_at(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> bool {
        if let Some(identity) = &self.scoped_identity {
            return identity
                .require(
                    "point.write",
                    avic_security_core::rbac::Scope::Station,
                    Some(installation_id),
                    Some(project_id),
                    Some(station_id),
                )
                .is_ok();
        }
        self.scopes.contains(POINT_WRITE_SCOPE)
            && (self.installation_ids.contains("*")
                || self.installation_ids.contains(installation_id))
            && self.can_read_station(project_id, station_id)
    }

    fn can_time_synchronize_bacnet_at(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> bool {
        if let Some(identity) = &self.scoped_identity {
            return identity
                .require(
                    BACNET_TIME_SYNC_SCOPE,
                    avic_security_core::rbac::Scope::Station,
                    Some(installation_id),
                    Some(project_id),
                    Some(station_id),
                )
                .is_ok();
        }
        self.scopes.contains(BACNET_TIME_SYNC_SCOPE)
            && (self.installation_ids.contains("*")
                || self.installation_ids.contains(installation_id))
            && self.can_read_station(project_id, station_id)
    }

    fn can_change_bacnet_device_id_at(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> bool {
        if let Some(identity) = &self.scoped_identity {
            return identity
                .require(
                    BACNET_CHANGE_DEVICE_ID_SCOPE,
                    avic_security_core::rbac::Scope::Station,
                    Some(installation_id),
                    Some(project_id),
                    Some(station_id),
                )
                .is_ok();
        }
        self.scopes.contains(BACNET_CHANGE_DEVICE_ID_SCOPE)
            && (self.installation_ids.contains("*")
                || self.installation_ids.contains(installation_id))
            && self.can_read_station(project_id, station_id)
    }

    fn can_read_driver_at(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> bool {
        if let Some(identity) = &self.scoped_identity {
            return identity
                .require(
                    "driver.read",
                    avic_security_core::rbac::Scope::Station,
                    Some(installation_id),
                    Some(project_id),
                    Some(station_id),
                )
                .is_ok();
        }
        self.scopes.contains(DRIVER_READ_SCOPE)
            && (self.installation_ids.contains("*")
                || self.installation_ids.contains(installation_id))
            && self.can_read_station(project_id, station_id)
    }

    fn can_configure_driver_at(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> bool {
        if let Some(identity) = &self.scoped_identity {
            return identity
                .require(
                    "driver.configure",
                    avic_security_core::rbac::Scope::Station,
                    Some(installation_id),
                    Some(project_id),
                    Some(station_id),
                )
                .is_ok();
        }
        self.scopes.contains(DRIVER_CONFIGURE_SCOPE)
            && (self.installation_ids.contains("*")
                || self.installation_ids.contains(installation_id))
            && self.can_read_station(project_id, station_id)
    }

    /// Convert only a trusted Security Core principal. HTTP input must never
    /// be used to construct either principal.
    pub fn from_security_principal(
        subject: impl Into<String>,
        principal: &avic_security_core::rbac::Principal,
    ) -> Self {
        let mut scopes = BTreeSet::new();
        if principal.permissions.contains("project.read")
            || principal.permissions.contains("station.read")
            || principal.permissions.contains("*")
        {
            scopes.insert(TREE_READ_SCOPE.to_owned());
        }
        if principal.permissions.contains("point.read") || principal.permissions.contains("*") {
            scopes.insert(RUNTIME_READ_SCOPE.to_owned());
        }
        if principal.permissions.contains("point.write")
            || principal.permissions.contains("engineering.point.write")
            || principal.permissions.contains("*")
        {
            scopes.insert(POINT_WRITE_SCOPE.to_owned());
        }
        if principal.permissions.contains("driver.read")
            || principal.permissions.contains("driver.configure")
            || principal.permissions.contains("driver.install")
            || principal.permissions.contains("*")
        {
            scopes.insert(DRIVER_READ_SCOPE.to_owned());
        }
        if principal.permissions.contains("driver.configure") || principal.permissions.contains("*")
        {
            scopes.insert(DRIVER_CONFIGURE_SCOPE.to_owned());
        }
        if principal.permissions.contains(BACNET_TIME_SYNC_SCOPE)
            || principal.permissions.contains("*")
        {
            scopes.insert(BACNET_TIME_SYNC_SCOPE.to_owned());
        }
        if principal
            .permissions
            .contains(BACNET_CHANGE_DEVICE_ID_SCOPE)
            || principal.permissions.contains("*")
        {
            scopes.insert(BACNET_CHANGE_DEVICE_ID_SCOPE.to_owned());
        }
        if principal.permissions.contains("history.configure")
            || principal.permissions.contains("*")
        {
            scopes.insert(HISTORY_CONFIGURE_SCOPE.to_owned());
        }
        if principal.permissions.contains(STATION_FILE_READ_SCOPE)
            || principal.permissions.contains("*")
        {
            scopes.insert(STATION_FILE_READ_SCOPE.to_owned());
        }
        Self::new_scoped(
            subject,
            scopes,
            principal.installation_ids.iter().cloned(),
            principal.project_ids.iter().cloned(),
            principal.station_grants.iter().cloned(),
        )
    }

    fn can_read_installation(&self, installation_id: &str) -> bool {
        self.installation_ids.contains("*") || self.installation_ids.contains(installation_id)
    }

    fn can_read_project(&self, project_id: &str) -> bool {
        self.project_ids.contains("*") || self.project_ids.contains(project_id)
    }

    fn can_read_station(&self, project_id: &str, station_id: &str) -> bool {
        self.can_read_project(project_id)
            || self
                .station_grants
                .contains(&(project_id.to_owned(), station_id.to_owned()))
            || self
                .station_grants
                .contains(&("*".to_owned(), "*".to_owned()))
    }

    fn can_read_station_file_at(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> bool {
        if let Some(identity) = &self.scoped_identity {
            return identity
                .require(
                    "station.file.read",
                    avic_security_core::rbac::Scope::Station,
                    Some(installation_id),
                    Some(project_id),
                    Some(station_id),
                )
                .is_ok();
        }
        self.scopes.contains(STATION_FILE_READ_SCOPE)
            && self.can_read_installation(installation_id)
            && self.can_read_station(project_id, station_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RuntimeStationKey {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
}

/// Canonical Workbench identity for one Supervisor-owned station inventory.
/// Installation ID is registered by the trusted deployment lifecycle and is
/// never accepted from an HTTP caller.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SupervisorStationKey {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
}

#[derive(Clone)]
struct SupervisorStationEntry {
    installation_id: String,
    client: Arc<dyn HostControlRequestClient>,
}

#[derive(Clone, Default)]
pub struct SupervisorWorkerRegistry {
    clients: Arc<RwLock<BTreeMap<SupervisorStationKey, SupervisorStationEntry>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisorRegistryError {
    InvalidKey,
    DuplicateStation,
    CapacityExceeded,
    Poisoned,
}

impl SupervisorWorkerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &self,
        key: SupervisorStationKey,
        installation_id: impl Into<String>,
        client: Arc<dyn HostControlRequestClient>,
    ) -> Result<(), SupervisorRegistryError> {
        let installation_id = installation_id.into();
        let valid_host_id = |value: &str| {
            !value.trim().is_empty()
                && value.len() <= 128
                && value.bytes().all(|byte| byte.is_ascii_graphic())
        };
        if !valid_host_id(&installation_id)
            || !valid_host_id(&key.project_id)
            || !valid_host_id(&key.application_id)
            || !valid_host_id(&key.station_id)
        {
            return Err(SupervisorRegistryError::InvalidKey);
        }
        let mut clients = self
            .clients
            .write()
            .map_err(|_| SupervisorRegistryError::Poisoned)?;
        if clients.contains_key(&key) {
            return Err(SupervisorRegistryError::DuplicateStation);
        }
        if clients.len() >= MAX_REGISTERED_RUNTIME_STATIONS {
            return Err(SupervisorRegistryError::CapacityExceeded);
        }
        clients.insert(
            key,
            SupervisorStationEntry {
                installation_id,
                client,
            },
        );
        Ok(())
    }

    pub fn unregister(&self, key: &SupervisorStationKey) -> Result<bool, SupervisorRegistryError> {
        let mut clients = self
            .clients
            .write()
            .map_err(|_| SupervisorRegistryError::Poisoned)?;
        Ok(clients.remove(key).is_some())
    }

    fn get(
        &self,
        key: &SupervisorStationKey,
    ) -> Result<Option<SupervisorStationEntry>, SupervisorRegistryError> {
        let clients = self
            .clients
            .read()
            .map_err(|_| SupervisorRegistryError::Poisoned)?;
        Ok(clients.get(key).cloned())
    }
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

    fn keys(&self) -> Result<Vec<RuntimeStationKey>, RuntimeRegistryError> {
        let clients = self
            .clients
            .read()
            .map_err(|_| RuntimeRegistryError::Poisoned)?;
        Ok(clients.keys().cloned().collect())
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
struct DiscoveryCommandContext {
    store: TransactionalEngineeringStore,
    registry: BlockTypeRegistry,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoveryInboxCommand {
    transaction_id: String,
    probe: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetPointLearnCommand {
    device_instance: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetPointDiscoverCommand {
    device_instance: u32,
    object_type: u32,
    object_instance: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetEventLogMetadataCommand {
    device_instance: u32,
    object_instance: u32,
    timeout_ms: u32,
}

impl BacnetEventLogMetadataCommand {
    fn validate(&self) -> Result<(), ApiError> {
        if self.device_instance > 4_194_302
            || self.object_instance > 4_194_302
            || !(100..=30_000).contains(&self.timeout_ms)
        {
            return Err(ApiError::BadRequest(
                "Invalid BACnet Event Log metadata request",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetEventLogReadRangeCommand {
    device_instance: u32,
    object_instance: u32,
    first_sequence: Option<u32>,
    count: u16,
    timeout_ms: u32,
    range_mode: Option<String>,
    reference_time: Option<BacnetHistoryReferenceTime>,
}

impl BacnetEventLogReadRangeCommand {
    fn validate(&self) -> Result<(), ApiError> {
        let mode = self.range_mode.as_deref().unwrap_or("sequence");
        if self.device_instance > 4_194_302
            || self.object_instance > 4_194_302
            || (mode == "sequence" && self.first_sequence.is_none_or(|sequence| sequence == 0))
            || self.first_sequence.is_some_and(|sequence| sequence == 0)
            || self.count == 0
            || self.count > 100
            || !(100..=30_000).contains(&self.timeout_ms)
            || self
                .range_mode
                .as_deref()
                .is_some_and(|mode| mode != "sequence" && mode != "time")
            || self.reference_time.is_some_and(|time| !time.is_valid())
            || (self.range_mode.as_deref() == Some("time") && self.reference_time.is_none())
            || (self.range_mode.as_deref() != Some("time") && self.reference_time.is_some())
        {
            return Err(ApiError::BadRequest(
                "Invalid BACnet Event Log ReadRange request",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetOwsEventQueryCommand {
    device_instance: u32,
    kind: BacnetOwsEventQueryKind,
    timeout_ms: u32,
    last_received_object_identifier:
        Option<avic_engineering_core::bacnet_server_contract::BacnetObjectId>,
}

impl BacnetOwsEventQueryCommand {
    fn validate(&self) -> Result<(), ApiError> {
        let plan = BacnetOwsEventQueryPlan {
            kind: self.kind,
            device_instance: self.device_instance,
            station_generation: 1,
            timeout_ms: self.timeout_ms,
            last_received_object_identifier: self.last_received_object_identifier,
        };
        plan.validate()
            .map_err(|_| ApiError::BadRequest("Invalid BACnet OWS event query"))?;
        Ok(())
    }

    fn worker_payload(&self) -> serde_json::Value {
        let mut payload = serde_json::json!({
            "device_instance": self.device_instance,
            "timeout_ms": self.timeout_ms,
        });
        if let Some(object) = self.last_received_object_identifier {
            payload["last_received_object_identifier"] = serde_json::json!({
                "object_type": object.object_type,
                "instance": object.instance,
            });
        }
        payload
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetPointWriteCommand {
    point_id: String,
    device_instance: u32,
    object_type: u32,
    object_instance: u32,
    priority: u8,
    value: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetCommandLeaseGrant {
    point_ids: Vec<String>,
    allowed_priorities: Vec<u8>,
    duration_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetCommandLeaseRenew {
    lease_id: String,
    point_id: String,
    duration_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetCommandLeaseRevoke {
    lease_id: String,
    point_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetScheduleDiscoverCommand {
    device_instance: u32,
    offset: u32,
    limit: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetScheduleDetailsCommand {
    device_instance: u32,
    object_instance: u32,
    exception_offset: u32,
    exception_limit: u32,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetCalendarImportCandidateCommand {
    calendar_id: String,
    calendar_name: String,
    object_instance: u32,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetCalendarImportCommand {
    transaction_id: String,
    device_id: String,
    calendar_id: String,
    calendar_name: String,
    device_instance: u32,
    object_instance: u32,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetScheduleImportCommand {
    transaction_id: String,
    device_id: String,
    schedule_id: String,
    schedule_name: String,
    device_instance: u32,
    object_instance: u32,
    /// Calendars selected in the same Learn operation. They are read fully and
    /// committed atomically with the Schedule so CalendarReferences never dangle.
    #[serde(default)]
    calendars: Vec<BacnetCalendarImportCandidateCommand>,
}

fn valid_bacnet_schedule_exception_page(events: &[serde_json::Value], offset: u64) -> bool {
    events.iter().enumerate().all(|(index, event)| {
        event.get("status").and_then(serde_json::Value::as_str) == Some("success")
            && event
                .get("typed_value")
                .is_some_and(|value| !value.is_null())
            && event.get("array_index").and_then(serde_json::Value::as_u64)
                == Some(offset + index as u64 + 1)
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetCalendarDetailsCommand {
    device_instance: u32,
    object_instance: u32,
    offset: u32,
    limit: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetPointImportCommand {
    transaction_id: String,
    device_instance: u32,
    points: Vec<BacnetPointImportCandidate>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetPointImportCandidate {
    id: String,
    name: String,
    object_type: u32,
    object_instance: u32,
    property_id: u32,
    array_index: Option<u32>,
    niagara_type: String,
    scalar: ScalarType,
    dimension: UnitDimension,
    unit_code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetPointArrayDiscoverCommand {
    device_instance: u32,
    object_type: u32,
    object_instance: u32,
    property_id: u32,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetHistoryReferenceTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    hundredths: u8,
}

impl BacnetHistoryReferenceTime {
    fn is_valid(self) -> bool {
        let leap_year = self.year.is_multiple_of(4)
            && (!self.year.is_multiple_of(100) || self.year.is_multiple_of(400));
        let max_day = match self.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap_year => 29,
            2 => 28,
            _ => 0,
        };
        (1900..=2155).contains(&self.year)
            && self.day >= 1
            && self.day <= max_day
            && self.hour <= 23
            && self.minute <= 59
            && self.second <= 59
            && self.hundredths <= 99
    }

    fn to_json(self) -> serde_json::Value {
        serde_json::json!({
            "year": self.year,
            "month": self.month,
            "day": self.day,
            "hour": self.hour,
            "minute": self.minute,
            "second": self.second,
            "hundredths": self.hundredths
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetHistoryImportCommand {
    device_instance: u32,
    object_type: u32,
    object_instance: u32,
    first_sequence: u32,
    count: u16,
    range_mode: Option<String>,
    reference_time: Option<BacnetHistoryReferenceTime>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetHistoryRecordsQuery {
    device_instance: u32,
    object_type: u32,
    object_instance: u32,
    limit: Option<usize>,
    before_order: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateStationHistoryCommand {
    transaction_id: String,
    expected_parent_transaction: String,
    history_id: String,
    point_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StationHistoryRecordsQuery {
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AcceptDiscoveredDeviceCommand {
    transaction_id: String,
    device_id: String,
    device_name: String,
    expected_generation: String,
    expected_application_revision: u64,
    expected_document_revision: u64,
    expected_station_revision: u64,
}

#[derive(Clone)]
struct StationFileApiContext {
    engineering_store: TransactionalEngineeringStore,
    resources: StationFileResourceStore,
}

#[derive(Clone)]
struct ApiState {
    station_files: Option<Arc<StationFileApiContext>>,
    tree: Arc<EngineeringTreeReadService>,
    runtimes: RuntimeStationRegistry,
    supervisors: SupervisorWorkerRegistry,
    read_slots: Arc<Semaphore>,
    history_collectors: Arc<Mutex<BTreeSet<(RuntimeStationKey, String)>>>,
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
    /// Station-owned lastWriteValue, cleared only after verified relinquish.
    last_write_value: Option<serde_json::Value>,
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

#[derive(Serialize)]
struct SupervisorWorkerSnapshotDto {
    project_id: String,
    application_id: String,
    station_id: String,
    application_revision: u64,
    station_revision: u64,
    runtime_state: &'static str,
    workers: Vec<serde_json::Value>,
}

#[derive(Debug)]
enum ApiError {
    Unauthorized,
    Forbidden,
    BadRequest(&'static str),
    NotFound,
    Conflict,
    LearnPageTooLarge,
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
            Self::LearnPageTooLarge => (
                StatusCode::SERVICE_UNAVAILABLE,
                "temporarily_unavailable",
                "BACnet Learn page exceeds the Host Control response limit",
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

/// Build the v1 read-only Engineering Tree router.
///
/// The parent HTTP host must put a validated EngineeringPrincipal in request
/// extensions. This router rejects missing identities and identities without
/// the explicit read scope. Mutation routes are intentionally absent.
pub fn router(tree: EngineeringTreeReadService) -> Router {
    router_with_runtime(tree, BTreeMap::new())
}

/// Build the Workbench read router directly from the authoritative committed
/// Project + Station + Binding snapshot store. New host composition roots
/// should use this constructor instead of opening the legacy project store.
pub fn router_with_transactional_store(
    store: TransactionalEngineeringStore,
    registry: BlockTypeRegistry,
) -> Router {
    router_with_transactional_store_and_runtime_registry(
        store,
        registry,
        RuntimeStationRegistry::new(),
    )
}

/// Transactional-store composition for hosts that also publish live Runtime
/// clients. Configuration reads always use the committed manifest snapshot;
/// live values remain an independent Runtime overlay.
pub fn router_with_transactional_store_and_runtime_registry(
    store: TransactionalEngineeringStore,
    registry: BlockTypeRegistry,
    runtimes: RuntimeStationRegistry,
) -> Router {
    let command = DiscoveryCommandContext {
        store: store.clone(),
        registry: registry.clone(),
    };
    let tree = EngineeringTreeReadService::new_transactional(store, registry);
    router_with_runtime_and_supervisor_registries_and_discovery(
        tree,
        runtimes,
        SupervisorWorkerRegistry::new(),
        Some(Arc::new(command)),
        None,
    )
}

/// Compose the canonical transactional tree, Station Runtime values, Supervisor
/// inventory and RBAC-protected discovery inbox commands under one Engineering API.
pub fn router_with_transactional_store_and_supervisor_registry(
    store: TransactionalEngineeringStore,
    registry: BlockTypeRegistry,
    runtimes: RuntimeStationRegistry,
    supervisors: SupervisorWorkerRegistry,
) -> Router {
    router_with_transactional_store_and_supervisor_registry_and_station_files(
        store,
        registry,
        runtimes,
        supervisors,
        None,
    )
}

pub fn router_with_transactional_store_and_supervisor_registry_and_station_files(
    store: TransactionalEngineeringStore,
    registry: BlockTypeRegistry,
    runtimes: RuntimeStationRegistry,
    supervisors: SupervisorWorkerRegistry,
    station_files: Option<StationFileResourceStore>,
) -> Router {
    let command = DiscoveryCommandContext {
        store: store.clone(),
        registry: registry.clone(),
    };
    let tree = EngineeringTreeReadService::new_transactional(store.clone(), registry);
    router_with_runtime_and_supervisor_registries_and_discovery(
        tree,
        runtimes,
        supervisors,
        Some(Arc::new(command)),
        station_files.map(|resources| {
            Arc::new(StationFileApiContext {
                engineering_store: store,
                resources,
            })
        }),
    )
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
    router_with_runtime_and_supervisor_registries(tree, runtimes, SupervisorWorkerRegistry::new())
}

/// Lifecycle composition root for the independent Station Runtime and
/// Supervisor registries. Supervisor process control is never exposed here.
pub fn router_with_runtime_and_supervisor_registries(
    tree: EngineeringTreeReadService,
    runtimes: RuntimeStationRegistry,
    supervisors: SupervisorWorkerRegistry,
) -> Router {
    router_with_runtime_and_supervisor_registries_and_discovery(
        tree,
        runtimes,
        supervisors,
        None,
        None,
    )
}

fn router_with_runtime_and_supervisor_registries_and_discovery(
    tree: EngineeringTreeReadService,
    runtimes: RuntimeStationRegistry,
    supervisors: SupervisorWorkerRegistry,
    discovery: Option<Arc<DiscoveryCommandContext>>,
    station_files: Option<Arc<StationFileApiContext>>,
) -> Router {
    let state = ApiState {
        station_files,
        tree: Arc::new(tree),
        runtimes,
        supervisors,
        read_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_READS)),
        history_collectors: Arc::new(Mutex::new(BTreeSet::new())),
    };

    if let Some(command) = discovery.as_ref() {
        if tokio::runtime::Handle::try_current().is_ok() {
            start_station_history_recovery_service(state.clone(), command.store.clone());
        }
    }

    let mut router = Router::new()
        .route("/api/v1/projects/:project_id/tree/children", get(children))
        .route("/api/v1/projects/:project_id/tree/search", get(search))
        .route(
            "/api/v1/projects/:project_id/tree/breadcrumbs",
            get(breadcrumbs),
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
            "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/supervisor/workers",
            get(supervisor_workers),
        );

    if state.station_files.is_some() {
        router = router
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/files",
                get(list_station_files),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/files/:file_id",
                get(read_station_file),
            );
    }

    if let Some(command) = discovery {
        router = router
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/stop",
                post(stop_bacnet_driver),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/start",
                post(start_bacnet_driver),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/discovery/inbox",
                post(record_discovery_inbox),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/learn",
                post(learn_bacnet_points),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/import",
                post(import_bacnet_points),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/discover",
                post(discover_bacnet_point),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/device-manager/who-has",
                post(who_has_bacnet_objects),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/device-manager/time-synchronize",
                post(time_synchronize_bacnet_device),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/device-manager/events/query",
                post(query_bacnet_device_events),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/event-log/metadata",
                post(read_bacnet_event_log_metadata),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/event-log/read-range",
                post(read_bacnet_event_log_page),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/device-manager/change-device-ids",
                post(change_bacnet_device_ids),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/schedules/discover",
                post(discover_bacnet_schedules),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/schedules/details",
                post(read_bacnet_schedule_details),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/schedules/import",
                post(import_bacnet_schedule),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/schedules/calendar-details",
                post(read_bacnet_calendar_details),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/schedules/calendars/import",
                post(import_bacnet_calendar),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/facets",
                post(discover_bacnet_point_facets),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/array-elements",
                post(discover_bacnet_point_array_elements),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/history/read-range",
                post(import_bacnet_history),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/history/records",
                get(read_bacnet_history_records),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/history",
                post(create_station_history),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/history/:history_id/records",
                get(read_station_history_samples),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/priority-array/check",
                post(check_bacnet_priority_array),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/write",
                post(write_bacnet_point),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/leases",
                post(grant_bacnet_command_lease),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/leases/renew",
                post(renew_bacnet_command_lease),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/drivers/:driver_id/points/leases/revoke",
                post(revoke_bacnet_command_lease),
            )
            .route(
                "/api/v1/projects/:project_id/applications/:application_id/stations/:station_id/networks/:network_id/drivers/:driver_id/discovery/:observation_id/accept",
                post(accept_discovered_device),
            )
            .layer(Extension(command));
    }

    router
        .with_state(state)
        .layer(middleware::from_fn(require_authenticated_principal))
}

#[derive(Serialize)]
struct StationFileListItem {
    file_id: String,
    file_ord: String,
    name: String,
    mime_type: String,
    revision: u64,
    read_only: bool,
    size_bytes: usize,
}

#[derive(Serialize)]
struct StationFileReadDto {
    file_id: String,
    file_ord: String,
    name: String,
    mime_type: String,
    revision: u64,
    read_only: bool,
    content: Vec<u8>,
}

fn current_station_file_generation(context: &StationFileApiContext) -> Result<u64, ApiError> {
    context
        .engineering_store
        .load_current_station_generation()
        .map_err(|_| ApiError::Unavailable)?
        .filter(|generation| *generation > 0)
        .ok_or(ApiError::Unavailable)
}

async fn list_station_files(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, _application_id, station_id)): Path<(String, String, String)>,
) -> Result<Json<Vec<StationFileListItem>>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&station_id)?;
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: _application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_station_file_at(&supervisor.installation_id, &project_id, &station_id) {
        return Err(ApiError::Forbidden);
    }
    let context = state.station_files.clone().ok_or(ApiError::Unavailable)?;
    let task = task::spawn_blocking(move || {
        let generation = current_station_file_generation(&context)?;
        let resources = context
            .resources
            .list(&station_id, generation)
            .map_err(|error| match error {
                avic_engineering_core::station_file_resource::StationFileResourceStoreError::NotFound => ApiError::NotFound,
                avic_engineering_core::station_file_resource::StationFileResourceStoreError::StaleGeneration { .. } => ApiError::Conflict,
                _ => ApiError::Unavailable,
            })?;
        Ok::<_, ApiError>(
            resources
                .into_iter()
                .map(|resource| StationFileListItem {
                    file_id: resource.file_id,
                    file_ord: resource.file_ord,
                    name: resource.name,
                    mime_type: resource.mime_type,
                    revision: resource.revision,
                    read_only: resource.read_only,
                    size_bytes: resource.content.len(),
                })
                .collect(),
        )
    });
    match time::timeout(READ_TIMEOUT, task).await {
        Ok(Ok(result)) => result.map(Json),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn read_station_file(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, _application_id, station_id, file_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
) -> Result<Json<StationFileReadDto>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&station_id)?;
    validate_id(&file_id)?;
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: _application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_station_file_at(&supervisor.installation_id, &project_id, &station_id) {
        return Err(ApiError::Forbidden);
    }
    let context = state.station_files.clone().ok_or(ApiError::Unavailable)?;
    let task = task::spawn_blocking(move || {
        let generation = current_station_file_generation(&context)?;
        let resource: StationFileResource = context.resources.load(&station_id, &file_id, generation)
            .map_err(|error| match error {
                avic_engineering_core::station_file_resource::StationFileResourceStoreError::NotFound => ApiError::NotFound,
                avic_engineering_core::station_file_resource::StationFileResourceStoreError::StaleGeneration { .. } => ApiError::Conflict,
                _ => ApiError::Unavailable,
            })?;
        Ok::<_, ApiError>(StationFileReadDto {
            file_id: resource.file_id,
            file_ord: resource.file_ord,
            name: resource.name,
            mime_type: resource.mime_type,
            revision: resource.revision,
            read_only: resource.read_only,
            content: resource.content,
        })
    });
    match time::timeout(READ_TIMEOUT, task).await {
        Ok(Ok(result)) => result.map(Json),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn record_discovery_inbox(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<DiscoveryInboxCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.transaction_id.trim().is_empty()
        || request.transaction_id.len() > 128
        || request
            .transaction_id
            .bytes()
            .any(|byte| byte.is_ascii_control())
        || !request.probe.is_object()
    {
        return Err(ApiError::BadRequest(
            "Invalid discovery transaction or probe",
        ));
    }

    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }

    let client = supervisor_entry.client.clone();
    let installation_id = supervisor_entry.installation_id.clone();
    let request_id = next_supervisor_request_id();
    let transaction_id = request.transaction_id;
    let probe = request.probe;
    let actor = principal.subject;
    let response_project_id = project_id.clone();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let mut batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        let (worker_id, runtime_generation, observations) =
            request_supervisor_discovery(SupervisorDiscoveryRequest {
                client,
                installation_id,
                project_id,
                station_id,
                driver_instance_id: driver_id,
                probe,
                request_id,
                expected_protocol: batch.protocol.clone(),
            })?;
        let accepted_count = observations.len();
        if accepted_count > 256 {
            return Err(ApiError::BadRequest(
                "Discovery result exceeds the bounded observation limit",
            ));
        }
        let application_revision = batch.expected_application_revision;
        let mut document_revision = batch.expected_document_revision;
        let mut station_revision = batch.expected_station_revision;
        let mut generation = batch.expected_generation.clone();
        let mut observation_ids = Vec::new();
        if accepted_count > 0 {
            batch.observations = observations;
            observation_ids = batch
                .observations
                .iter()
                .map(|observation| observation.id.clone())
                .collect();
            let manifest = store
                .record_discovery_observations(&transaction_id, &batch, &actor, &registry)
                .map_err(|_| ApiError::Conflict)?;
            generation = manifest.transaction_id;
            document_revision = document_revision.checked_add(1).ok_or(ApiError::Internal)?;
            station_revision = station_revision.checked_add(1).ok_or(ApiError::Internal)?;
        }
        Ok::<_, ApiError>((
            worker_id,
            runtime_generation,
            accepted_count,
            generation,
            batch.station_id,
            batch.driver_id,
            application_revision,
            document_revision,
            station_revision,
            observation_ids,
        ))
    });
    match time::timeout(Duration::from_secs(20), task).await {
        Ok(Ok(Ok((
            worker_id,
            runtime_generation,
            accepted_count,
            generation,
            station,
            driver,
            application_revision,
            document_revision,
            station_revision,
            observation_ids,
        )))) => Ok(Json(serde_json::json!({
            "accepted": accepted_count,
            "persisted": accepted_count > 0,
            "worker_id": worker_id,
            "runtime_generation": runtime_generation,
            "project_id": response_project_id,
            "station_id": station,
            "driver_id": driver,
            "generation": generation,
            "application_revision": application_revision,
            "document_revision": document_revision,
            "station_revision": station_revision,
            "observation_ids": observation_ids
        }))),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_join_error)) => Err(ApiError::Internal),
        Err(_elapsed) => Err(ApiError::Unavailable),
    }
}

/// A selected Niagara PointLearn type must be compatible with the live
/// PropertyInfo ASN declaration. Engineering units/facets remain user-editable,
/// but the browser cannot turn a Boolean/string/unsupported BACnet property
/// into a numeric point by changing the submitted scalar type.
fn bacnet_scalar_matches_niagara_proposal(
    scalar: ScalarType,
    object_type: u32,
    property_id: u32,
    asn_type: i32,
    property_type: Option<&str>,
    point_type: &str,
    array_index: Option<u32>,
) -> bool {
    let target_type = match point_type {
        "BNumericPoint" | "BNumericWritable" => LearnTargetType::NumericPoint,
        "BBooleanPoint" | "BBooleanWritable" => LearnTargetType::BooleanPoint,
        "BEnumPoint" | "BEnumWritable" => LearnTargetType::EnumPoint,
        "BStringPoint" => LearnTargetType::StringPoint,
        // CharacterStringValue command writes are not implemented by the current
        // BACnet command channel/C worker. Never import a WritablePoint that
        // Station Runtime cannot safely dispatch end-to-end.
        _ => return false,
    };
    let candidate = PointLearnCandidate {
        object_type,
        property_id,
        array_index,
        asn_type,
        declared_type: property_type.map(str::to_owned),
    };
    if !niagara_point_learn_types(&candidate).contains(&target_type) {
        return false;
    }

    match target_type {
        LearnTargetType::NumericPoint => matches!(
            scalar,
            ScalarType::I32
                | ScalarType::I64
                | ScalarType::U32
                | ScalarType::U64
                | ScalarType::F32
                | ScalarType::F64
        ),
        LearnTargetType::BooleanPoint => scalar == ScalarType::Bool,
        LearnTargetType::EnumPoint => matches!(scalar, ScalarType::I32 | ScalarType::U32),
        LearnTargetType::StringPoint => scalar == ScalarType::String,
        _ => false,
    }
}

/// A successful Priority_Array probe grants command access only to the
/// exact Present_Value binding. Other properties on the same commandable
/// object remain read-only, matching Niagara's writable-point semantics.
fn bacnet_import_candidate_is_writable(candidate: &BacnetPointImportCandidate) -> bool {
    matches!(
        candidate.niagara_type.as_str(),
        "BNumericWritable" | "BBooleanWritable" | "BEnumWritable" | "BStringWritable"
    )
}

/// A Niagara WritablePoint is distinct from a read-only Point. Promote it
/// only when the exact scalar Present_Value binding passed the live
/// Priority_Array probe. Read-only Point choices never inherit command rights.
fn bacnet_import_write_value_matches_object(candidate: &BacnetPointImportCandidate) -> bool {
    // Keep Station's scalar type aligned with the value tag accepted by the
    // BACnet command channel and C worker for each supported commandable object.
    match candidate.object_type {
        1 | 2 => matches!(candidate.scalar, ScalarType::F32 | ScalarType::F64),
        4 | 5 => candidate.scalar == ScalarType::Bool,
        14 | 19 => matches!(candidate.scalar, ScalarType::I32 | ScalarType::U32),
        _ => false,
    }
}

fn bacnet_import_write_type_is_verified(
    candidate: &BacnetPointImportCandidate,
    writable_objects: &BTreeSet<(u32, u32)>,
) -> bool {
    !bacnet_import_candidate_is_writable(candidate)
        || (candidate.property_id == 85
            && candidate.array_index.is_none()
            && bacnet_import_write_value_matches_object(candidate)
            && writable_objects.contains(&(candidate.object_type, candidate.object_instance)))
}

fn bacnet_import_point_access(
    candidate: &BacnetPointImportCandidate,
    writable_objects: &BTreeSet<(u32, u32)>,
) -> PointAccess {
    if bacnet_import_candidate_is_writable(candidate)
        && bacnet_import_write_type_is_verified(candidate, writable_objects)
    {
        PointAccess::ReadWrite
    } else {
        PointAccess::ReadOnly
    }
}

fn validate_bacnet_import_property(
    candidate: &BacnetPointImportCandidate,
    discovered_result: &serde_json::Value,
    array_result: Option<&serde_json::Value>,
) -> Result<(), ApiError> {
    if discovered_result
        .get("object_type")
        .and_then(serde_json::Value::as_u64)
        != Some(candidate.object_type as u64)
        || discovered_result
            .get("object_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(candidate.object_instance as u64)
    {
        return Err(ApiError::Conflict);
    }
    let properties = discovered_result
        .get("properties")
        .and_then(serde_json::Value::as_array)
        .ok_or(ApiError::Unavailable)?;
    let property = properties
        .iter()
        .find(|property| {
            property
                .get("property_id")
                .and_then(serde_json::Value::as_u64)
                == Some(candidate.property_id as u64)
        })
        .ok_or(ApiError::Conflict)?;
    // Niagara HTML5 BacnetPointUxManager.getPropertyInfo() creates an
    // Unknown Proprietary PropertyInfo (-6) when vendor and generic catalogues
    // both miss the property. Keep this distinct from classic Workbench's
    // value-derived PointLearn fallback.
    let (property_is_array, asn_type, property_type) =
        if let Some(property_metadata) = property.get("property_metadata") {
            let property_is_array = property_metadata
                .get("is_array")
                .and_then(serde_json::Value::as_bool)
                .ok_or(ApiError::Unavailable)?;
            let asn_type = property_metadata
                .get("asn_type")
                .and_then(serde_json::Value::as_i64)
                .and_then(|value| i32::try_from(value).ok())
                .ok_or(ApiError::Unavailable)?;
            let property_type = property_metadata
                .get("niagara_type")
                .or_else(|| property_metadata.get("type"))
                .and_then(serde_json::Value::as_str);
            (property_is_array, asn_type, property_type)
        } else {
            (false, -6, None)
        };
    if (candidate.array_index.is_some() && !property_is_array)
        || !bacnet_scalar_matches_niagara_proposal(
            candidate.scalar,
            candidate.object_type,
            candidate.property_id,
            asn_type,
            property_type,
            &candidate.niagara_type,
            candidate.array_index,
        )
    {
        return Err(ApiError::Conflict);
    }
    if let Some(array_index) = candidate.array_index {
        let array_result = array_result.ok_or(ApiError::Unavailable)?;
        if array_result
            .get("property_id")
            .and_then(serde_json::Value::as_u64)
            != Some(candidate.property_id as u64)
        {
            return Err(ApiError::Conflict);
        }
        let element_count = array_result
            .get("element_count")
            .and_then(serde_json::Value::as_u64)
            .ok_or(ApiError::Unavailable)?;
        if array_index == 0 {
            // Niagara exposes index zero only as the ARRAY length, never as
            // an importable ELEMENT or physical point.
            return Err(ApiError::Conflict);
        }
        if array_index as u64 > element_count {
            return Err(ApiError::Conflict);
        }
        let elements = array_result
            .get("elements")
            .and_then(serde_json::Value::as_array)
            .ok_or(ApiError::Unavailable)?;
        if !elements.iter().any(|element| {
            element
                .get("array_index")
                .and_then(serde_json::Value::as_u64)
                == Some(array_index as u64)
        }) {
            return Err(ApiError::Conflict);
        }
    }
    Ok(())
}

async fn import_bacnet_points(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetPointImportCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [&project_id, &application_id, &station_id, &driver_id] {
        validate_id(id)?;
    }
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.transaction_id.trim().is_empty()
        || request.transaction_id.len() > 128
        || request
            .transaction_id
            .bytes()
            .any(|byte| byte.is_ascii_control())
        || request.device_instance > 4_194_302
        || request.points.is_empty()
        || request.points.len() > 512
    {
        return Err(ApiError::BadRequest("Invalid BACnet point import command"));
    }

    let supervisor_key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&supervisor_key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let supervisor_client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let store = command.store.clone();
    let registry = command.registry.clone();
    let actor = principal.subject;
    let transaction_id = request.transaction_id.clone();
    let accepted_ids: Vec<String> = request
        .points
        .iter()
        .map(|point| point.id.clone())
        .collect();
    let task = task::spawn_blocking(move || {
        let (generation, snapshot, _) = store
            .load_current(&registry)
            .map_err(|_| ApiError::Unavailable)?
            .ok_or(ApiError::NotFound)?;
        if snapshot.project.id != project_id {
            return Err(ApiError::Conflict);
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == application_id)
            .ok_or(ApiError::NotFound)?;
        let document = snapshot
            .stations
            .iter()
            .find(|item| item.project_id == project_id && item.application_id == application_id)
            .ok_or(ApiError::NotFound)?;
        if document.application_revision != application.revision {
            return Err(ApiError::Conflict);
        }
        let station = document
            .stations
            .iter()
            .find(|item| item.id == station_id)
            .ok_or(ApiError::NotFound)?;
        let (network, driver) = station
            .networks
            .iter()
            .find_map(|network| {
                network
                    .drivers
                    .iter()
                    .find(|driver| driver.id == driver_id)
                    .map(|driver| (network, driver))
            })
            .ok_or(ApiError::NotFound)?;
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or(ApiError::Conflict)?;
        if manifest.protocol.0 != "bacnet" {
            return Err(ApiError::BadRequest(
                "Point Import is available only for BACnet drivers",
            ));
        }
        let mut matching_devices = driver.devices.iter().filter(|item| {
            bacnet_device_instance_from_protocol_address(&item.protocol_address)
                == Some(request.device_instance)
        });
        let device = matching_devices.next().ok_or(ApiError::NotFound)?;
        if matching_devices.next().is_some() {
            return Err(ApiError::Conflict);
        }

        // Import is not allowed to trust browser-supplied Learn results.
        // Re-run BACnet Object_List discovery through the authenticated
        // Supervisor and bind every imported point to this live device result.
        for candidate in &request.points {
            validate_id(&candidate.id)?;
            if candidate.name.trim().is_empty()
                || candidate.name.len() > 256
                || candidate.object_type >= 64
                || candidate.object_instance > 4_194_302
                || candidate.property_id > 4_194_303
                || candidate
                    .array_index
                    .is_some_and(|index| index == 0 || index > 4_194_303)
                || candidate.unit_code.trim().is_empty()
                || candidate.unit_code.len() > 64
            {
                return Err(ApiError::BadRequest("Invalid BACnet point candidate"));
            }
        }
        // Re-run the complete paged BACnet Learn through the authenticated
        // Supervisor. The collector validates every page and worker generation.
        let learned_objects =
            collect_bacnet_learn_objects(request.device_instance, |offset, limit| {
                request_supervisor_bacnet_point_command(
                    supervisor_client.clone(),
                    installation_id.clone(),
                    project_id.clone(),
                    station_id.clone(),
                    driver_id.clone(),
                    next_supervisor_request_id(),
                    "learn_bacnet_points",
                    serde_json::json!({
                        "device_instance": request.device_instance,
                        "timeout_ms": 10000,
                        "offset": offset,
                        "limit": limit
                    }),
                )
            })?;
        for candidate in &request.points {
            let object_exists = learned_objects.iter().any(|object| {
                object
                    .get("object_type")
                    .and_then(serde_json::Value::as_u64)
                    == Some(candidate.object_type as u64)
                    && object
                        .get("object_instance")
                        .and_then(serde_json::Value::as_u64)
                        == Some(candidate.object_instance as u64)
            });
            if !object_exists {
                return Err(ApiError::Conflict);
            }
        }

        // Verify the exact property binding against live BACnet reads. The
        // browser's selected property ID is never accepted as proof of support.
        // Reuse one Discover result for all points on the same BACnet object.
        let mut verified_objects = BTreeMap::new();
        for candidate in &request.points {
            let key = (candidate.object_type, candidate.object_instance);
            if let std::collections::btree_map::Entry::Vacant(entry) = verified_objects.entry(key) {
                let discovered = request_supervisor_bacnet_point_command(
                    supervisor_client.clone(),
                    installation_id.clone(),
                    project_id.clone(),
                    station_id.clone(),
                    driver_id.clone(),
                    next_supervisor_request_id(),
                    "discover_bacnet_point",
                    serde_json::json!({
                        "device_instance": request.device_instance,
                        "object_type": candidate.object_type,
                        "object_instance": candidate.object_instance,
                        "timeout_ms": 10000
                    }),
                )?;
                let discovered_result = discovered
                    .get("result")
                    .and_then(serde_json::Value::as_object)
                    .ok_or(ApiError::Unavailable)?;
                if discovered_result
                    .get("object_type")
                    .and_then(serde_json::Value::as_u64)
                    != Some(candidate.object_type as u64)
                    || discovered_result
                        .get("object_instance")
                        .and_then(serde_json::Value::as_u64)
                        != Some(candidate.object_instance as u64)
                {
                    return Err(ApiError::Conflict);
                }
                entry.insert(discovered);
            }
            let discovered = verified_objects.get(&key).ok_or(ApiError::Unavailable)?;
            let array_result = if candidate.array_index.is_some() {
                let result = request_supervisor_bacnet_point_command(
                    supervisor_client.clone(),
                    installation_id.clone(),
                    project_id.clone(),
                    station_id.clone(),
                    driver_id.clone(),
                    next_supervisor_request_id(),
                    "discover_bacnet_point_array_elements",
                    serde_json::json!({
                        "device_instance": request.device_instance,
                        "object_type": candidate.object_type,
                        "object_instance": candidate.object_instance,
                        "property_id": candidate.property_id,
                        "timeout_ms": 10000
                    }),
                )?;
                let result = result.get("result").cloned().ok_or(ApiError::Unavailable)?;
                Some(result)
            } else {
                None
            };
            validate_bacnet_import_property(
                candidate,
                discovered.get("result").ok_or(ApiError::Unavailable)?,
                array_result.as_ref(),
            )?;
        }

        // Niagara BacnetPointManager applies one device-facet read per
        // object, then filters the returned facets per PropertyInfo.facetControl.
        // Cache by the verified object identity; never trust browser-supplied facets.
        let mut device_facets_by_object = BTreeMap::new();
        for (object_type, object_instance) in verified_objects.keys() {
            let facets = request_supervisor_bacnet_point_command(
                supervisor_client.clone(),
                installation_id.clone(),
                project_id.clone(),
                station_id.clone(),
                driver_id.clone(),
                next_supervisor_request_id(),
                "discover_bacnet_point_facets",
                serde_json::json!({
                    "device_instance": request.device_instance,
                    "object_type": object_type,
                    "object_instance": object_instance,
                    "timeout_ms": 10000
                }),
            )
            .ok()
            .and_then(|record| record.get("result").cloned())
            .and_then(|result| result.get("facets").cloned());
            device_facets_by_object.insert((*object_type, *object_instance), facets);
        }

        // Grant physical BACnet write access only when the remote object is
        // commandable, the imported binding is Present_Value, and the live
        // Priority_Array probe succeeds. Unknown or unreadable arrays remain
        // read-only; a writable-looking object type alone is never authority.
        let mut writable_objects = BTreeSet::new();
        let mut checked_write_objects = BTreeSet::new();
        for candidate in &request.points {
            let key = (candidate.object_type, candidate.object_instance);
            let commandable_type = matches!(candidate.object_type, 1 | 2 | 4 | 5 | 14 | 19);
            if candidate.property_id != 85
                || candidate.array_index.is_some()
                || !commandable_type
                || !checked_write_objects.insert(key)
            {
                continue;
            }
            if let Ok(check) = request_supervisor_bacnet_point_command(
                supervisor_client.clone(),
                installation_id.clone(),
                project_id.clone(),
                station_id.clone(),
                driver_id.clone(),
                next_supervisor_request_id(),
                "check_bacnet_priority_array",
                serde_json::json!({
                    "device_instance": request.device_instance,
                    "object_type": candidate.object_type,
                    "object_instance": candidate.object_instance,
                    "timeout_ms": 10000
                }),
            ) {
                if check
                    .get("result")
                    .and_then(serde_json::Value::as_object)
                    .and_then(|result| result.get("supported"))
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
                {
                    writable_objects.insert(key);
                }
            }
        }

        // Preserve Niagara's distinct Point vs WritablePoint choice. A
        // WritablePoint is accepted only when the live Present_Value
        // Priority_Array probe succeeded; it must never silently degrade to
        // read-only, and a read-only Point never gains command authority.
        if request
            .points
            .iter()
            .any(|candidate| !bacnet_import_write_type_is_verified(candidate, &writable_objects))
        {
            return Err(ApiError::Conflict);
        }

        let mut points = Vec::with_capacity(request.points.len());
        for candidate in &request.points {
            validate_id(&candidate.id)?;
            if candidate.name.trim().is_empty()
                || candidate.name.len() > 256
                || candidate.object_type >= 64
                || candidate.object_instance > 4_194_302
                || candidate.property_id > 4_194_303
                || candidate
                    .array_index
                    .is_some_and(|index| index == 0 || index > 4_194_303)
                || candidate.unit_code.trim().is_empty()
                || candidate.unit_code.len() > 64
            {
                return Err(ApiError::BadRequest("Invalid BACnet point candidate"));
            }
            let discovered_result = verified_objects
                .get(&(candidate.object_type, candidate.object_instance))
                .and_then(|record| record.get("result"))
                .ok_or(ApiError::Unavailable)?;
            let discovered_properties = discovered_result
                .get("properties")
                .and_then(serde_json::Value::as_array)
                .ok_or(ApiError::Unavailable)?;
            let property = discovered_properties
                .iter()
                .find(|property| {
                    property
                        .get("property_id")
                        .and_then(serde_json::Value::as_u64)
                        == Some(candidate.property_id as u64)
                })
                .ok_or(ApiError::Conflict)?;
            let property_metadata = property.get("property_metadata");
            let asn_type = property_metadata
                .and_then(|metadata| metadata.get("asn_type"))
                .and_then(serde_json::Value::as_i64)
                .and_then(|value| i32::try_from(value).ok())
                .or_else(|| {
                    avic_engineering_core::bacnet_niagara_property_catalog::niagara_property_asn_type(
                        candidate.object_type,
                        candidate.property_id,
                    )
                });
            let property_name = property_metadata
                .and_then(|metadata| metadata.get("name"))
                .and_then(serde_json::Value::as_str)
                .filter(|name| !name.trim().is_empty() && name.len() <= 128)
                .map(str::to_owned);
            let facet_control = property_metadata
                .and_then(|metadata| metadata.get("facet_control"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("no");
            let device_facets = device_facets_by_object
                .get(&(candidate.object_type, candidate.object_instance))
                .and_then(Option::as_ref)
                .and_then(serde_json::Value::as_array)
                .map(|facets| {
                    let selected: Vec<_> = facets
                        .iter()
                        .filter(|facet| {
                            let property_id =
                                facet.get("property_id").and_then(serde_json::Value::as_u64);
                            match facet_control {
                                "no" => false,
                                "units" => property_id == Some(117),
                                _ => property_id != Some(87),
                            }
                        })
                        .cloned()
                        .collect();
                    serde_json::Value::Array(selected)
                });
            let description = discovered_properties
                .iter()
                .find(|item| {
                    item.get("property_id").and_then(serde_json::Value::as_u64) == Some(28)
                })
                .and_then(|item| {
                    item.get("typed_value")
                        .and_then(|value| value.get("value"))
                        .or_else(|| item.get("value"))
                })
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let control_point_facets = if candidate.niagara_type.starts_with("BBoolean") {
                serde_json::json!({"trueText":"true","falseText":"false"})
            } else if candidate.niagara_type.starts_with("BNumeric") {
                serde_json::json!({"units":candidate.unit_code.trim(),"precision":1,"min":"-Infinity","max":"Infinity"})
            } else if candidate.niagara_type.starts_with("BEnum") {
                serde_json::json!({"range":{"kind":"default"}})
            } else {
                serde_json::json!({})
            };
            let proxy = BacnetProxyExt {
                device_instance: request.device_instance,
                object_type: candidate.object_type,
                object_instance: candidate.object_instance,
                property_id: candidate.property_id,
                array_index: candidate.array_index,
                write_priority: 16,
                enabled: true,
                tuning_policy_name: None,
                asn_type,
                facets: Some(control_point_facets),
                device_facets,
                conversion: None,
                description,
                niagara_type: Some(candidate.niagara_type.clone()),
                property_name,
            };
            let source_binding = match proxy.array_index {
                Some(index) => format!(
                    "bacnet://device/{}/object/{}:{}/property/{}/array/{}",
                    proxy.device_instance,
                    proxy.object_type,
                    proxy.object_instance,
                    proxy.property_id,
                    index
                ),
                None => format!(
                    "bacnet://device/{}/object/{}:{}/property/{}",
                    proxy.device_instance,
                    proxy.object_type,
                    proxy.object_instance,
                    proxy.property_id
                ),
            };
            points.push(PhysicalPointCandidate {
                id: candidate.id.clone(),
                name: candidate.name.trim().to_owned(),
                value_type: PointValueType {
                    scalar: candidate.scalar,
                    dimension: candidate.dimension,
                    unit_code: candidate.unit_code.trim().to_owned(),
                },
                source_binding,
                quality_semantics: QualitySemantics::ReportedBySource,
                access: bacnet_import_point_access(candidate, &writable_objects),
                bacnet_priority_array_verified: bacnet_import_candidate_is_writable(candidate)
                    && bacnet_import_write_type_is_verified(candidate, &writable_objects),
                bacnet_proxy: Some(proxy),
            });
        }
        let batch = PhysicalPointAcceptanceBatch {
            project_id: project_id.clone(),
            application_id: application_id.clone(),
            station_id: station_id.clone(),
            network_id: network.id.clone(),
            driver_id: driver_id.clone(),
            device_id: device.id.clone(),
            device_protocol_address: device.protocol_address.clone(),
            protocol: "bacnet".into(),
            expected_generation: generation,
            expected_application_revision: application.revision,
            expected_document_revision: document.revision,
            expected_station_revision: station.revision,
            points,
        };
        store
            .accept_physical_input_points(&transaction_id, &batch, &actor, &registry)
            .map_err(|_| ApiError::Conflict)
    });
    match time::timeout(Duration::from_secs(1800), task).await {
        Ok(Ok(Ok(manifest))) => Ok(Json(serde_json::json!({
            "accepted": true,
            "point_ids": accepted_ids,
            "generation": manifest.transaction_id,
            "access": "per_point_verified"
        }))),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

fn collect_bacnet_learn_objects<F>(
    device_instance: u32,
    mut request_page: F,
) -> Result<Vec<serde_json::Value>, ApiError>
where
    F: FnMut(u64, u64) -> Result<serde_json::Value, ApiError>,
{
    const MAX_LEARN_OBJECTS: u64 = 4096;
    let mut objects = Vec::new();
    let mut offset = 0u64;
    let mut total_count = None;
    let mut worker_id: Option<String> = None;
    let mut runtime_generation = None;
    let mut preferred_page_size = INITIAL_LEARN_PAGE_SIZE;

    loop {
        let (page, page_size) = request_bacnet_learn_page_with_backoff_from(
            offset,
            preferred_page_size,
            &mut request_page,
        )?;
        preferred_page_size = page_size;
        let page_worker_id = page
            .get("worker_id")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or(ApiError::Unavailable)?;
        let page_generation = page
            .get("runtime_generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or(ApiError::Unavailable)?;
        let result = page.get("result").ok_or(ApiError::Unavailable)?;
        let page_objects = result
            .get("objects")
            .and_then(serde_json::Value::as_array)
            .ok_or(ApiError::Unavailable)?;
        let page_total = result
            .get("object_count")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value <= MAX_LEARN_OBJECTS)
            .ok_or(ApiError::Unavailable)?;
        let page_count = result
            .get("page_count")
            .and_then(serde_json::Value::as_u64)
            .ok_or(ApiError::Unavailable)?;
        let has_more = result
            .get("has_more")
            .and_then(serde_json::Value::as_bool)
            .ok_or(ApiError::Unavailable)?;
        let next_offset = result
            .get("next_offset")
            .and_then(serde_json::Value::as_u64)
            .ok_or(ApiError::Unavailable)?;
        let expected_page_count = page_size.min(page_total.saturating_sub(offset));

        if result.get("complete").and_then(serde_json::Value::as_bool) != Some(true)
            || result
                .get("device_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(device_instance as u64)
            || result.get("offset").and_then(serde_json::Value::as_u64) != Some(offset)
            || page_count != expected_page_count
            || page_objects.len() as u64 != expected_page_count
            || next_offset != offset + expected_page_count
            || has_more != (next_offset < page_total)
            || total_count.is_some_and(|expected| expected != page_total)
            || worker_id
                .as_deref()
                .is_some_and(|expected| expected != page_worker_id)
            || runtime_generation.is_some_and(|expected| expected != page_generation)
            || page_objects.iter().enumerate().any(|(index, object)| {
                object
                    .get("array_index")
                    .and_then(serde_json::Value::as_u64)
                    != Some(offset + index as u64 + 1)
                    || object
                        .get("object_type")
                        .and_then(serde_json::Value::as_u64)
                        .is_none_or(|value| value >= 64)
                    || object
                        .get("object_instance")
                        .and_then(serde_json::Value::as_u64)
                        .is_none_or(|value| value > 4_194_302)
            })
        {
            return Err(ApiError::Conflict);
        }

        total_count = Some(page_total);
        worker_id.get_or_insert_with(|| page_worker_id.to_owned());
        runtime_generation.get_or_insert(page_generation);
        objects.extend(page_objects.iter().cloned());

        if !has_more {
            if next_offset != page_total || objects.len() as u64 != page_total {
                return Err(ApiError::Conflict);
            }
            break;
        }
        if next_offset <= offset || next_offset >= page_total {
            return Err(ApiError::Conflict);
        }
        offset = next_offset;
    }

    Ok(objects)
}

fn next_bacnet_learn_page_size(current: u64) -> Option<u64> {
    match current {
        40 => Some(20),
        20 => Some(10),
        10 => Some(5),
        5 => Some(1),
        _ => None,
    }
}

const INITIAL_LEARN_PAGE_SIZE: u64 = 40;

fn merge_bacnet_learn_page_metadata(
    aggregate: &mut serde_json::Value,
    page: &serde_json::Value,
) -> Result<(), ApiError> {
    let aggregate_object = aggregate.as_object_mut().ok_or(ApiError::Unavailable)?;
    // These values describe the device and must remain stable for the
    // duration of one Learn operation.
    for key in [
        "read_property_multiple_supported",
        "segmentation_transmit_supported",
        "remote_max_apdu",
        "local_max_apdu",
        "negotiated_max_apdu",
    ] {
        if aggregate_object.get(key) != page.get(key) {
            return Err(ApiError::Unavailable);
        }
    }

    // The RPM group size and transport choices are page-local planning
    // metadata. Payload size can change between pages, including the final
    // short page, so retain "mixed" rather than rejecting the inventory.
    for key in [
        "rpm_initial_group_size",
        "rpm_plan_mode",
        "object_name_strategy",
        "learn_properties_strategy",
    ] {
        if aggregate_object.get(key) != page.get(key) {
            aggregate_object.insert(
                key.to_owned(),
                serde_json::Value::String("mixed".to_owned()),
            );
        }
    }
    Ok(())
}

fn request_bacnet_learn_page_with_backoff_from<F>(
    offset: u64,
    preferred_page_size: u64,
    mut request_page: F,
) -> Result<(serde_json::Value, u64), ApiError>
where
    F: FnMut(u64, u64) -> Result<serde_json::Value, ApiError>,
{
    let mut page_size = preferred_page_size;
    loop {
        match request_page(offset, page_size) {
            Ok(page) => return Ok((page, page_size)),
            Err(ApiError::LearnPageTooLarge) => {
                page_size = next_bacnet_learn_page_size(page_size).ok_or(ApiError::Unavailable)?;
            }
            Err(error) => return Err(error),
        }
    }
}

async fn stop_bacnet_driver(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;

    let batch = current_discovery_batch(
        &command.store,
        &command.registry,
        &project_id,
        &application_id,
        &station_id,
        &driver_id,
    )?;
    if batch.protocol != "bacnet" {
        return Err(ApiError::BadRequest(
            "Driver Stop endpoint is reserved for BACnet drivers",
        ));
    }

    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_configure_driver_at(&entry.installation_id, &project_id, &station_id) {
        return Err(ApiError::Forbidden);
    }

    let client = entry.client;
    let installation_id = entry.installation_id;
    let request_id = next_supervisor_request_id();
    let task = task::spawn_blocking(move || {
        request_supervisor_stop_driver_instance(
            client,
            &installation_id,
            &project_id,
            &station_id,
            &driver_id,
            &request_id,
        )
    });
    match time::timeout(Duration::from_secs(30), task).await {
        Ok(Ok(result)) => result.map(Json),
        Ok(Err(_join_error)) => Err(ApiError::Internal),
        Err(_elapsed) => Err(ApiError::Unavailable),
    }
}

fn request_supervisor_stop_driver_instance(
    client: Arc<dyn HostControlRequestClient>,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    request_id: &str,
) -> Result<serde_json::Value, ApiError> {
    let body = serde_json::to_vec(&serde_json::json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": HOST_CONTROL_MUTATION_VERSION,
        "request_id": request_id,
        "operation": "stop_driver_instance",
        "payload": {
            "installation_id": installation_id,
            "project_id": project_id,
            "station_id": station_id,
            "driver_instance_id": driver_instance_id
        }
    }))
    .map_err(|_| ApiError::Internal)?;
    let response = client
        .request(body, Duration::from_secs(25))
        .map_err(|_| ApiError::Unavailable)?;
    let response: serde_json::Value =
        serde_json::from_slice(&response).map_err(|_| ApiError::Unavailable)?;
    if response.get("contract").and_then(serde_json::Value::as_str) != Some(HOST_CONTROL_CONTRACT)
        || response.get("version").and_then(serde_json::Value::as_u64)
            != Some(HOST_CONTROL_MUTATION_VERSION)
        || response
            .get("request_id")
            .and_then(serde_json::Value::as_str)
            != Some(request_id)
        || response.get("ok").and_then(serde_json::Value::as_bool) != Some(true)
    {
        return Err(ApiError::Unavailable);
    }
    let result = response
        .get("result")
        .filter(|value| value.is_object())
        .cloned()
        .ok_or(ApiError::Unavailable)?;
    if result.get("state").and_then(serde_json::Value::as_str) != Some("stopped") {
        return Err(ApiError::Unavailable);
    }
    Ok(result)
}

async fn start_bacnet_driver(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;

    let batch = current_discovery_batch(
        &command.store,
        &command.registry,
        &project_id,
        &application_id,
        &station_id,
        &driver_id,
    )?;
    if batch.protocol != "bacnet" {
        return Err(ApiError::BadRequest(
            "Driver Start endpoint is reserved for BACnet drivers",
        ));
    }

    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_configure_driver_at(&entry.installation_id, &project_id, &station_id) {
        return Err(ApiError::Forbidden);
    }

    let client = entry.client;
    let installation_id = entry.installation_id;
    let request_id = next_supervisor_request_id();
    let task = task::spawn_blocking(move || {
        request_supervisor_start_driver_instance(
            client,
            &installation_id,
            &project_id,
            &station_id,
            &driver_id,
            &request_id,
        )
    });
    match time::timeout(Duration::from_secs(30), task).await {
        Ok(Ok(result)) => result.map(Json),
        Ok(Err(_join_error)) => Err(ApiError::Internal),
        Err(_elapsed) => Err(ApiError::Unavailable),
    }
}

fn request_supervisor_start_driver_instance(
    client: Arc<dyn HostControlRequestClient>,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    driver_instance_id: &str,
    request_id: &str,
) -> Result<serde_json::Value, ApiError> {
    let body = serde_json::to_vec(&serde_json::json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": HOST_CONTROL_MUTATION_VERSION,
        "request_id": request_id,
        "operation": "start_driver_instance",
        "payload": {
            "installation_id": installation_id,
            "project_id": project_id,
            "station_id": station_id,
            "driver_instance_id": driver_instance_id
        }
    }))
    .map_err(|_| ApiError::Internal)?;
    let response = client
        .request(body, Duration::from_secs(25))
        .map_err(|_| ApiError::Unavailable)?;
    let response: serde_json::Value =
        serde_json::from_slice(&response).map_err(|_| ApiError::Unavailable)?;
    if response.get("contract").and_then(serde_json::Value::as_str) != Some(HOST_CONTROL_CONTRACT)
        || response.get("version").and_then(serde_json::Value::as_u64)
            != Some(HOST_CONTROL_MUTATION_VERSION)
        || response
            .get("request_id")
            .and_then(serde_json::Value::as_str)
            != Some(request_id)
        || response.get("ok").and_then(serde_json::Value::as_bool) != Some(true)
    {
        return Err(ApiError::Unavailable);
    }
    let result = response
        .get("result")
        .filter(|value| value.is_object())
        .cloned()
        .ok_or(ApiError::Unavailable)?;
    if result.get("state").and_then(serde_json::Value::as_str) != Some("running") {
        return Err(ApiError::Unavailable);
    }
    Ok(result)
}

async fn learn_bacnet_points(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetPointLearnCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_302 {
        return Err(ApiError::BadRequest(
            "Invalid BACnet Point Learn device instance",
        ));
    }

    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id)
        || !principal.can_read_driver_at(
            &supervisor_entry.installation_id,
            &project_id,
            &station_id,
        )
    {
        return Err(ApiError::Forbidden);
    }

    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        const MAX_LEARN_OBJECTS: u64 = 4096;
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Point Learn is available only for BACnet/IP drivers",
            ));
        }

        let mut offset = 0u64;
        let mut final_page_size: u64;
        let mut pages_collected = 0u64;
        let mut total_count = None;
        let mut worker_id: Option<String> = None;
        let mut runtime_generation = None;
        let mut preferred_page_size = INITIAL_LEARN_PAGE_SIZE;
        let mut aggregate: Option<serde_json::Value> = None;
        let mut all_objects = Vec::new();
        let mut all_names = Vec::new();
        let mut all_properties = Vec::new();

        loop {
            let (page, successful_page_size) = request_bacnet_learn_page_with_backoff_from(
                offset,
                preferred_page_size,
                |page_offset, limit| {
                    request_supervisor_bacnet_point_command(
                        client.clone(),
                        installation_id.clone(),
                        project_id.clone(),
                        station_id.clone(),
                        driver_id.clone(),
                        next_supervisor_request_id(),
                        "learn_bacnet_points",
                        serde_json::json!({
                            "device_instance": request.device_instance,
                            "timeout_ms": 10000,
                            "offset": page_offset,
                            "limit": limit
                        }),
                    )
                },
            )?;
            let page_size = successful_page_size;
            preferred_page_size = page_size;
            final_page_size = page_size;
            let page_worker_id = page
                .get("worker_id")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or(ApiError::Unavailable)?;
            let page_generation = page
                .get("runtime_generation")
                .and_then(serde_json::Value::as_u64)
                .filter(|value| *value > 0)
                .ok_or(ApiError::Unavailable)?;
            let page_result = page.get("result").cloned().ok_or(ApiError::Unavailable)?;
            let page_objects = page_result
                .get("objects")
                .and_then(serde_json::Value::as_array)
                .ok_or(ApiError::Unavailable)?;
            let page_names = page_result
                .get("object_names")
                .and_then(serde_json::Value::as_array)
                .ok_or(ApiError::Unavailable)?;
            let page_properties = page_result
                .get("object_properties")
                .and_then(serde_json::Value::as_array)
                .ok_or(ApiError::Unavailable)?;
            let page_total = page_result
                .get("object_count")
                .and_then(serde_json::Value::as_u64)
                .filter(|value| *value <= MAX_LEARN_OBJECTS)
                .ok_or(ApiError::Unavailable)?;
            let page_count = page_result
                .get("page_count")
                .and_then(serde_json::Value::as_u64)
                .ok_or(ApiError::Unavailable)?;
            let has_more = page_result
                .get("has_more")
                .and_then(serde_json::Value::as_bool)
                .ok_or(ApiError::Unavailable)?;
            let next_offset = page_result
                .get("next_offset")
                .and_then(serde_json::Value::as_u64)
                .ok_or(ApiError::Unavailable)?;

            let expected_page_count = page_size.min(page_total.saturating_sub(offset));
            if page_result
                .get("complete")
                .and_then(serde_json::Value::as_bool)
                != Some(true)
                || page_result
                    .get("offset")
                    .and_then(serde_json::Value::as_u64)
                    != Some(offset)
                || page_count != expected_page_count
                || page_objects.len() as u64 != expected_page_count
                || next_offset != offset + expected_page_count
                || has_more != (next_offset < page_total)
                || page_names.len() != page_objects.len()
                || page_properties.len() != page_objects.len() * 2
                || page_objects.iter().enumerate().any(|(index, object)| {
                    object
                        .get("array_index")
                        .and_then(serde_json::Value::as_u64)
                        != Some(offset + index as u64 + 1)
                })
                || total_count.is_some_and(|expected| expected != page_total)
                || worker_id
                    .as_deref()
                    .is_some_and(|expected| expected != page_worker_id)
                || runtime_generation.is_some_and(|expected| expected != page_generation)
            {
                return Err(ApiError::Unavailable);
            }

            total_count = Some(page_total);
            pages_collected = pages_collected.saturating_add(1);
            worker_id.get_or_insert_with(|| page_worker_id.to_owned());
            runtime_generation.get_or_insert(page_generation);
            all_objects.extend(page_objects.iter().cloned());
            all_names.extend(page_names.iter().cloned());
            all_properties.extend(page_properties.iter().cloned());

            if let Some(first) = aggregate.as_mut() {
                merge_bacnet_learn_page_metadata(first, &page_result)?;
            } else {
                aggregate = Some(page_result.clone());
            }

            if !has_more {
                if next_offset != page_total || all_objects.len() as u64 != page_total {
                    return Err(ApiError::Unavailable);
                }
                break;
            }
            if next_offset <= offset || next_offset >= page_total {
                return Err(ApiError::Unavailable);
            }
            offset = next_offset;
        }

        let mut result = aggregate.ok_or(ApiError::Unavailable)?;
        let result_object = result.as_object_mut().ok_or(ApiError::Unavailable)?;
        result_object.insert("objects".to_owned(), serde_json::Value::Array(all_objects));
        result_object.insert(
            "object_names".to_owned(),
            serde_json::Value::Array(all_names),
        );
        result_object.insert(
            "object_properties".to_owned(),
            serde_json::Value::Array(all_properties),
        );
        result_object.insert("complete".to_owned(), serde_json::Value::Bool(true));
        result_object.insert("paged".to_owned(), serde_json::Value::Bool(true));
        result_object.insert("offset".to_owned(), serde_json::Value::from(0));
        result_object.insert(
            "page_size".to_owned(),
            serde_json::Value::from(final_page_size),
        );
        let _ = result_object.remove("page_count");
        result_object.insert(
            "pages_collected".to_owned(),
            serde_json::Value::from(pages_collected),
        );
        result_object.insert("has_more".to_owned(), serde_json::Value::Bool(false));
        result_object.insert(
            "next_offset".to_owned(),
            serde_json::Value::from(total_count.unwrap_or(0)),
        );

        // Mirror Niagara PointLearn.isExisting(): identify an existing point
        // by device + Object ID + Property ID + Array Index. Write priority
        // deliberately does not participate in this identity.
        let (_, latest_snapshot, _) = store
            .load_current(&registry)
            .map_err(|_| ApiError::Unavailable)?
            .ok_or(ApiError::NotFound)?;
        let latest_document = latest_snapshot
            .stations
            .iter()
            .find(|document| {
                document.project_id == project_id && document.application_id == application_id
            })
            .ok_or(ApiError::NotFound)?;
        if latest_document.application_revision != batch.expected_application_revision
            || latest_document.revision != batch.expected_document_revision
        {
            return Err(ApiError::Conflict);
        }
        let latest_station = latest_document
            .stations
            .iter()
            .find(|station| station.id == station_id)
            .ok_or(ApiError::NotFound)?;
        if latest_station.revision != batch.expected_station_revision {
            return Err(ApiError::Conflict);
        }
        let existing_points = latest_station
            .points
            .iter()
            .filter_map(|point| {
                let proxy = point.bacnet_proxy.as_ref()?;
                let belongs_to_driver = matches!(
                    &point.owner,
                    PointOwner::Physical { driver_id: owner_driver_id, .. }
                        if owner_driver_id == &driver_id
                );
                (belongs_to_driver && proxy.device_instance == request.device_instance).then(|| {
                    let source_binding = match &point.owner {
                        PointOwner::Physical { source_binding, .. } => source_binding.as_str(),
                        _ => "",
                    };
                    serde_json::json!({
                        "point_id": point.id,
                        "name": point.name,
                        "path": format!("station/{}/points/{}", station_id, point.id),
                        "object_type": proxy.object_type,
                        "object_instance": proxy.object_instance,
                        "property_id": proxy.property_id,
                        "array_index": proxy.array_index,
                        "point_scalar": point.value_type.scalar,
                        "point_dimension": point.value_type.dimension,
                        "unit_code": point.value_type.unit_code,
                        "direction": point.direction,
                        "access": point.access,
                        "write_priority": proxy.write_priority,
                        "enabled": proxy.enabled,
                        "tuning_policy_name": proxy.tuning_policy_name,
                        "asn_type": proxy.asn_type,
                        "niagara_type": proxy.niagara_type,
                        "facets": proxy.facets,
                        "device_facets": proxy.device_facets,
                        "conversion": proxy.conversion,
                        "description": proxy.description,
                        "property_name": proxy.property_name,
                        "source_binding": source_binding,
                        "revision": point.revision
                    })
                })
            })
            .collect::<Vec<_>>();
        result_object.insert(
            "existing_points".to_owned(),
            serde_json::Value::Array(existing_points),
        );

        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "worker": {
                "worker_id": worker_id.ok_or(ApiError::Unavailable)?,
                "runtime_generation": runtime_generation.ok_or(ApiError::Unavailable)?,
                "result": result
            }
        }))
    });
    match time::timeout(Duration::from_secs(1800), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn who_has_bacnet_objects(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetWhoHasRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    request
        .validate()
        .map_err(|_| ApiError::BadRequest("Invalid Niagara BACnet Who-Has request"))?;

    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }

    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Who-Has is available only for BACnet/IP drivers",
            ));
        }
        let probe = serde_json::to_value(request).map_err(|_| ApiError::Internal)?;
        let result = request_supervisor_bacnet_point_command_with_timeout(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "who_has_bacnet_objects",
            serde_json::json!({ "probe": probe }),
            Duration::from_secs(40),
        )?;
        let worker_result = result.get("result").cloned().ok_or(ApiError::Unavailable)?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "worker_id": result.get("worker_id"),
            "runtime_generation": result.get("runtime_generation"),
            "who_has": worker_result
        }))
    });
    match time::timeout(Duration::from_secs(45), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

/// Execute the Niagara Device Manager batch against the live BACnet Worker,
/// then commit only readback-confirmed mappings under the Station generation
/// CAS. A lost CAS triggers a reverse Worker operation for the confirmed prefix.
async fn change_bacnet_device_ids(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetChangeDeviceIdsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    request
        .validate()
        .map_err(|_| ApiError::BadRequest("Invalid BACnet Change Device ID batch"))?;
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_change_bacnet_device_id_at(
        &supervisor_entry.installation_id,
        &project_id,
        &station_id,
    ) {
        return Err(ApiError::Forbidden);
    }
    let session_token = principal
        .session_token
        .clone()
        .ok_or(ApiError::Unauthorized)?;
    let actor = principal.subject.clone();
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let transaction_id = format!("bacnet-change-device-id-{request_id}");
    let store = command.store.clone();
    let registry = command.registry.clone();
    let batch_timeout_secs = (request.current_device_instances.len() as u64)
        .saturating_mul(15)
        .saturating_add(30);
    let task =
        task::spawn_blocking(move || {
            let (_, mut snapshot, _, expected_station_generation) = store
                .load_current_with_station_generation(&registry)
                .map_err(|_| ApiError::Unavailable)?
                .ok_or(ApiError::NotFound)?;
            let document = snapshot
                .stations
                .iter_mut()
                .find(|document| {
                    document.project_id == project_id && document.application_id == application_id
                })
                .ok_or(ApiError::NotFound)?;
            let (manifest_id, manifest_version) = document
                .stations
                .iter()
                .find(|station| station.id == station_id)
                .and_then(|station| {
                    station
                        .networks
                        .iter()
                        .flat_map(|network| network.drivers.iter())
                        .find(|driver| driver.id == driver_id)
                })
                .map(|driver| (driver.manifest_id.clone(), driver.manifest_version))
                .ok_or(ApiError::NotFound)?;
            let driver_manifest = document
                .driver_catalog
                .iter()
                .find(|manifest| manifest.id == manifest_id && manifest.version == manifest_version)
                .ok_or(ApiError::Conflict)?;
            if driver_manifest.protocol.0 != "bacnet" {
                return Err(ApiError::BadRequest(
                    "Change Device ID is available only for BACnet drivers",
                ));
            }
            let station = document
                .stations
                .iter_mut()
                .find(|station| station.id == station_id)
                .ok_or(ApiError::NotFound)?;
            let driver = station
                .networks
                .iter_mut()
                .flat_map(|network| network.drivers.iter_mut())
                .find(|driver| driver.id == driver_id)
                .ok_or(ApiError::NotFound)?;
            let mut configured_instances = std::collections::BTreeSet::new();
            for device in &driver.devices {
                let instance =
                    bacnet_device_instance_from_protocol_address(&device.protocol_address)
                        .ok_or(ApiError::Conflict)?;
                if !configured_instances.insert(instance) {
                    return Err(ApiError::Conflict);
                }
            }
            if request
                .current_device_instances
                .iter()
                .any(|instance| !configured_instances.contains(instance))
            {
                return Err(ApiError::Conflict);
            }
            request
                .validate_against_station_devices(&configured_instances)
                .map_err(|_| ApiError::Conflict)?;

            let mut probe = serde_json::to_value(&request).map_err(|_| ApiError::Internal)?;
            let object = probe.as_object_mut().ok_or(ApiError::Internal)?;
            object.insert("timeout_ms".to_owned(), serde_json::json!(5_000));
            let result = request_supervisor_bacnet_point_command_with_timeout(
                client.clone(),
                installation_id.clone(),
                project_id.clone(),
                station_id.clone(),
                driver_id.clone(),
                request_id.clone(),
                "change_bacnet_device_ids",
                serde_json::json!({ "session_token": session_token.clone(), "probe": probe }),
                Duration::from_secs(batch_timeout_secs),
            )?;
            let changed = result
                .get("result")
                .and_then(|value| value.get("changed"))
                .and_then(serde_json::Value::as_array)
                .ok_or(ApiError::Unavailable)?;
            let all_writes_acknowledged = result
                .get("result")
                .and_then(|value| value.get("all_writes_acknowledged"))
                .and_then(serde_json::Value::as_bool)
                .ok_or(ApiError::Unavailable)?;
            let reconciliation_required = result
                .get("result")
                .and_then(|value| value.get("reconciliation_required"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let all_readbacks_verified = result
                .get("result")
                .and_then(|value| value.get("all_readbacks_verified"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);

            // Never persist a partial remote batch into the Station model. Niagara
            // Device Manager separates remote operation outcome from configured
            // Station identity: only the fully readback-verified batch may commit.
            if changed.len() > request.current_device_instances.len() {
                return Err(ApiError::Unavailable);
            }
            let mut observed = std::collections::BTreeSet::new();
            for change in changed.iter() {
                let old_instance = change
                    .get("old_device_instance")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or(ApiError::Unavailable)?;
                let new_instance = change
                    .get("new_device_instance")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or(ApiError::Unavailable)?;
                let expected = request
                    .current_device_instances
                    .iter()
                    .position(|value| *value == old_instance)
                    .and_then(|index| request.new_device_instances.get(index))
                    .copied();
                if expected != Some(new_instance) || !observed.insert(old_instance) {
                    return Err(ApiError::Unavailable);
                }
            }
            let complete_batch = changed.len() == request.current_device_instances.len()
                && observed.len() == request.current_device_instances.len();
            if !all_writes_acknowledged || !all_readbacks_verified || !complete_batch {
                if !reconciliation_required {
                    return Err(ApiError::Unavailable);
                }
                return Ok(serde_json::json!({
                    "project_id": project_id,
                    "station_id": station_id,
                    "driver_id": driver_id,
                    "worker_id": result.get("worker_id"),
                    "runtime_generation": result.get("runtime_generation"),
                    "change": result.get("result"),
                    "all_writes_acknowledged": all_writes_acknowledged,
                    "all_readbacks_verified": all_readbacks_verified,
                    "reconciliation_required": true,
                    "station_configuration_committed": false
                }));
            }

            for change in changed {
                let old_instance = change
                    .get("old_device_instance")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or(ApiError::Unavailable)?;
                let new_instance = change
                    .get("new_device_instance")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or(ApiError::Unavailable)?;
                let mut matching_device = None;
                for device in &mut driver.devices {
                    if bacnet_device_instance_from_protocol_address(&device.protocol_address)
                        == Some(old_instance)
                    {
                        if matching_device.is_some() {
                            return Err(ApiError::Conflict);
                        }
                        matching_device = Some(device);
                    }
                }
                let device = matching_device.ok_or(ApiError::Conflict)?;
                let next_address = if device.protocol_address.starts_with("device:") {
                    format!("device:{new_instance}")
                } else if let Some((prefix, _)) =
                    device.protocol_address.rsplit_once("/device-instance/")
                {
                    format!("{prefix}/device-instance/{new_instance}")
                } else {
                    return Err(ApiError::Conflict);
                };
                device.protocol_address = next_address;
                device.revision = device.revision.checked_add(1).ok_or(ApiError::Conflict)?;

                for point in &mut station.points {
                    let belongs_to_device = matches!(
                        &point.owner,
                        avic_engineering_core::station_model::PointOwner::Physical {
                            driver_id: point_driver_id,
                            device_id,
                            ..
                        } if point_driver_id == &driver_id && device_id == &device.id
                    );
                    if belongs_to_device {
                        if let Some(proxy) = point.bacnet_proxy.as_mut() {
                            if proxy.device_instance == old_instance {
                                proxy.device_instance = new_instance;
                                point.revision =
                                    point.revision.checked_add(1).ok_or(ApiError::Conflict)?;
                            }
                        }
                    }
                }
                for schedule in station.bacnet_schedules.iter_mut().filter(|item| {
                    item.driver_id == driver_id && item.device_instance == old_instance
                }) {
                    schedule.device_instance = new_instance;
                    schedule.revision =
                        schedule.revision.checked_add(1).ok_or(ApiError::Conflict)?;
                }
                for calendar in station.bacnet_calendars.iter_mut().filter(|item| {
                    item.driver_id == driver_id && item.device_instance == old_instance
                }) {
                    calendar.device_instance = new_instance;
                    calendar.revision =
                        calendar.revision.checked_add(1).ok_or(ApiError::Conflict)?;
                }
                for notification_class in
                    station
                        .bacnet_notification_classes
                        .iter_mut()
                        .filter(|item| {
                            item.driver_id == driver_id && item.device_instance == old_instance
                        })
                {
                    notification_class.device_instance = new_instance;
                    notification_class.revision = notification_class
                        .revision
                        .checked_add(1)
                        .ok_or(ApiError::Conflict)?;
                }
                for enrollment in station.bacnet_event_enrollments.iter_mut().filter(|item| {
                    item.driver_id == driver_id && item.device_instance == old_instance
                }) {
                    enrollment.device_instance = new_instance;
                    enrollment.revision = enrollment
                        .revision
                        .checked_add(1)
                        .ok_or(ApiError::Conflict)?;
                }
                for trend_log in station.bacnet_trend_logs.iter_mut().filter(|item| {
                    item.driver_id == driver_id && item.device_instance == old_instance
                }) {
                    trend_log.device_instance = new_instance;
                    trend_log.revision = trend_log
                        .revision
                        .checked_add(1)
                        .ok_or(ApiError::Conflict)?;
                }
            }
            driver.revision = driver.revision.checked_add(1).ok_or(ApiError::Conflict)?;
            station.revision = station.revision.checked_add(1).ok_or(ApiError::Conflict)?;
            document.revision = document.revision.checked_add(1).ok_or(ApiError::Conflict)?;
            if store
                .commit_with_expected_station_generation(
                    &transaction_id,
                    expected_station_generation,
                    &snapshot,
                    &actor,
                    &registry,
                )
                .is_err()
            {
                // The remote devices have already changed. If the Station CAS lost
                // to a concurrent engineering edit, attempt a fenced reverse change
                // so the network and the still-current Station model do not diverge.
                let rollback_current = changed
                    .iter()
                    .filter_map(|change| {
                        change
                            .get("new_device_instance")
                            .and_then(serde_json::Value::as_u64)
                    })
                    .collect::<Vec<_>>();
                let rollback_targets = changed
                    .iter()
                    .filter_map(|change| {
                        change
                            .get("old_device_instance")
                            .and_then(serde_json::Value::as_u64)
                    })
                    .collect::<Vec<_>>();
                let rollback_probe = serde_json::json!({
                    "current_device_instances": rollback_current,
                    "new_device_instances": rollback_targets,
                    "timeout_ms": 5_000
                });
                let rollback = request_supervisor_bacnet_point_command_with_timeout(
                    client,
                    installation_id,
                    project_id.clone(),
                    station_id.clone(),
                    driver_id.clone(),
                    next_supervisor_request_id(),
                    "change_bacnet_device_ids",
                    serde_json::json!({
                        "session_token": session_token,
                        "probe": rollback_probe
                    }),
                    Duration::from_secs(batch_timeout_secs),
                );
                let rollback_completed = rollback
                    .as_ref()
                    .ok()
                    .and_then(|value| value.get("result"))
                    .is_some_and(|value| {
                        value
                            .get("all_writes_acknowledged")
                            .and_then(serde_json::Value::as_bool)
                            == Some(true)
                            && value
                                .get("all_readbacks_verified")
                                .and_then(serde_json::Value::as_bool)
                                == Some(true)
                            && value
                                .get("reconciliation_required")
                                .and_then(serde_json::Value::as_bool)
                                == Some(false)
                    });
                return if rollback_completed {
                    Err(ApiError::Conflict)
                } else {
                    Err(ApiError::Unavailable)
                };
            }

            Ok::<_, ApiError>(serde_json::json!({
                "project_id": project_id,
                "station_id": station_id,
                "driver_id": driver_id,
                "worker_id": result.get("worker_id"),
                "runtime_generation": result.get("runtime_generation"),
                "change": result.get("result"),
                "all_writes_acknowledged": all_writes_acknowledged,
                "all_readbacks_verified": all_readbacks_verified,
                "reconciliation_required": reconciliation_required,
                "station_configuration_committed": true
            }))
        });
    match time::timeout(
        Duration::from_secs(batch_timeout_secs.saturating_add(5)),
        task,
    )
    .await
    {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn time_synchronize_bacnet_device(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetTimeSyncRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_time_synchronize_bacnet_at(
        &supervisor_entry.installation_id,
        &project_id,
        &station_id,
    ) {
        return Err(ApiError::Forbidden);
    }
    let session_token = principal
        .session_token
        .clone()
        .ok_or(ApiError::Unauthorized)?;
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Time Synchronization is available only for BACnet drivers",
            ));
        }
        let probe = serde_json::to_value(request).map_err(|_| ApiError::Internal)?;
        let result = request_supervisor_bacnet_point_command_with_timeout(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "time_synchronize_bacnet_device",
            serde_json::json!({ "session_token": session_token, "probe": probe }),
            Duration::from_secs(25),
        )?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "worker_id": result.get("worker_id"),
            "runtime_generation": result.get("runtime_generation"),
            "time_synchronization": result.get("result")
        }))
    });
    match time::timeout(Duration::from_secs(30), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

/// Niagara OWS Device Manager: GetEventInformation with continuation and
/// GetAlarmSummary fallback. C owns only APDU transport/decode; Rust validates
/// the complete response against the selected service and active runtime epoch.
async fn query_bacnet_device_events(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetOwsEventQueryCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    request.validate()?;
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Event queries are available only for BACnet drivers",
            ));
        }
        let worker_payload = serde_json::json!({
            "probe": request.worker_payload(),
        });
        let result = request_supervisor_bacnet_point_command_with_timeout(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            request.kind.worker_command(),
            worker_payload,
            Duration::from_secs(35),
        )?;
        let worker_result = result.get("result").ok_or(ApiError::Unavailable)?;
        let runtime_generation = result
            .get("runtime_generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or(ApiError::Unavailable)?;
        let validated = BacnetOwsEventQueryResult::from_worker_json(
            worker_result,
            request.kind,
            request.device_instance,
            runtime_generation,
        )
        .map_err(|_| ApiError::Unavailable)?;
        let next_page = validated
            .next_page_plan(request.timeout_ms)
            .map_err(|_| ApiError::Unavailable)?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "worker_id": result.get("worker_id"),
            "runtime_generation": runtime_generation,
            "event_query": validated,
            "next_page": next_page,
        }))
    });
    match time::timeout(Duration::from_secs(40), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

/// Niagara Event Log initialization reads Total_Record_Count (145) and
/// Record_Count (141) independently before choosing the retained sequence range.
async fn read_bacnet_event_log_metadata(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetEventLogMetadataCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    request.validate()?;
    if !principal.scopes.contains(DRIVER_READ_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Event Log metadata is available only for BACnet drivers",
            ));
        }
        let read_property = |property_id: u32| {
            request_supervisor_bacnet_point_command_with_timeout(
                client.clone(),
                installation_id.clone(),
                project_id.clone(),
                station_id.clone(),
                driver_id.clone(),
                next_supervisor_request_id(),
                "read_bacnet_point",
                serde_json::json!({
                    "device_instance": request.device_instance,
                    "object_type": 25,
                    "object_instance": request.object_instance,
                    "property_id": property_id,
                    "array_index": u32::MAX,
                    "timeout_ms": request.timeout_ms,
                }),
                Duration::from_millis(request.timeout_ms as u64 + 5_000),
            )
        };
        let total_response = read_property(145)?;
        let record_response = read_property(141)?;
        let total_record_count = bacnet_history_unsigned_property(&total_response, 145)?;
        let record_count = bacnet_history_unsigned_property(&record_response, 141)?;
        let total_generation = total_response
            .get("runtime_generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or(ApiError::Unavailable)?;
        let record_generation = record_response
            .get("runtime_generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or(ApiError::Unavailable)?;
        if total_generation != record_generation {
            return Err(ApiError::Unavailable);
        }
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_type": 25,
            "object_instance": request.object_instance,
            "runtime_generation": total_generation,
            "total_record_count": total_record_count,
            "record_count": record_count,
        }))
    });
    match time::timeout(Duration::from_secs(40), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

/// Niagara Event Log import page. The Station cursor remains the owner of
/// committed sequence state; this endpoint only acquires one bounded page.
async fn read_bacnet_event_log_page(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetEventLogReadRangeCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    request.validate()?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Event Log import is available only for BACnet drivers",
            ));
        }
        let archive_path = store.root_dir().join("station-history").join(format!(
            "{}-{}-{}-{}.jsonl",
            history_archive_component(&project_id),
            history_archive_component(&application_id),
            history_archive_component(&station_id),
            history_archive_component(&driver_id)
        ));
        let (mut archive, _) = HistoryArchiveFileStore::open(
            archive_path,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )
        .map_err(|_| ApiError::Unavailable)?;
        // The last committed archive row is the authoritative Station cursor.
        // A caller-supplied first_sequence is only the bootstrap cursor.
        let previous_records = archive.read_records_for_object(
            request.device_instance,
            25,
            request.object_instance,
            None,
            1,
        );
        let effective_first_sequence = previous_records
            .first()
            .map(|(_, previous)| {
                if previous.sequence == u32::MAX {
                    1
                } else {
                    previous.sequence + 1
                }
            })
            .unwrap_or_else(|| request.first_sequence.unwrap_or(1));
        let worker_payload = serde_json::json!({
            "device_instance": request.device_instance,
            "object_type": 25,
            "object_instance": request.object_instance,
            "first_sequence": effective_first_sequence,
            "count": request.count,
            "range_mode": request.range_mode.as_deref().unwrap_or("sequence"),
            "timeout_ms": request.timeout_ms,
        });
        let worker_payload = if let Some(reference_time) = request.reference_time {
            let mut payload = worker_payload;
            payload["reference_time"] = reference_time.to_json();
            payload
        } else {
            worker_payload
        };
        let result = request_supervisor_bacnet_point_command_with_timeout(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "read_bacnet_history",
            worker_payload,
            Duration::from_millis(request.timeout_ms as u64 + 5_000),
        )?;
        let worker_result = result.get("result").ok_or(ApiError::Unavailable)?;
        if worker_result
            .get("object_type")
            .and_then(serde_json::Value::as_u64)
            != Some(25)
            || worker_result
                .get("object_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(request.object_instance as u64)
        {
            return Err(ApiError::Unavailable);
        }
        let response_first = worker_result
            .get("first_sequence")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value != 0)
            .ok_or(ApiError::Unavailable)?;
        if request.range_mode.as_deref() != Some("time")
            && effective_first_sequence != response_first
        {
            return Err(ApiError::Unavailable);
        }
        let records = worker_result
            .get("records")
            .and_then(serde_json::Value::as_array)
            .filter(|records| !records.is_empty() && records.len() <= request.count as usize)
            .ok_or(ApiError::Unavailable)?;
        if worker_result
            .get("item_count")
            .and_then(serde_json::Value::as_u64)
            != Some(records.len() as u64)
        {
            return Err(ApiError::Unavailable);
        }
        let mut expected = response_first;
        let mut typed_records = Vec::with_capacity(records.len());
        let mut archive_records = Vec::with_capacity(records.len());
        for record in records {
            if record.get("sequence").and_then(serde_json::Value::as_u64) != Some(expected as u64)
                || record
                    .get("status_flags")
                    .and_then(serde_json::Value::as_u64)
                    .is_none_or(|flags| flags > 15)
            {
                return Err(ApiError::Unavailable);
            }
            let decoded =
                EventLogRecord::from_worker_json(record).map_err(|_| ApiError::Unavailable)?;
            let timestamp = record
                .get("timestamp")
                .cloned()
                .ok_or(ApiError::Unavailable)?;
            let datum_tag = record
                .get("datum_tag")
                .and_then(serde_json::Value::as_u64)
                .and_then(|tag| u8::try_from(tag).ok())
                .ok_or(ApiError::Unavailable)?;
            let status_flags = record
                .get("status_flags")
                .and_then(serde_json::Value::as_u64)
                .and_then(|flags| u32::try_from(flags).ok())
                .ok_or(ApiError::Unavailable)?;
            let value = serde_json::to_value(&decoded).map_err(|_| ApiError::Internal)?;
            archive_records.push(HistoryArchiveRecord {
                project_id: project_id.clone(),
                application_id: application_id.clone(),
                station_id: station_id.clone(),
                driver_id: driver_id.clone(),
                runtime_generation: result
                    .get("runtime_generation")
                    .and_then(serde_json::Value::as_u64)
                    .filter(|generation| *generation > 0)
                    .ok_or(ApiError::Unavailable)?,
                device_instance: request.device_instance,
                object_type: 25,
                object_instance: request.object_instance,
                sequence: expected,
                datum_tag,
                status_flags,
                timestamp,
                value,
            });
            typed_records.push(serde_json::json!({
                "sequence_number": expected,
                "record": decoded,
                "record_status_flags": status_flags,
            }));
            expected = if expected == u32::MAX {
                1
            } else {
                expected + 1
            };
        }
        let appended_records = archive
            .append_page(&archive_records)
            .map_err(|_| ApiError::Unavailable)?;
        let archive_record_count = archive.record_count();
        let digest_bytes =
            Sha256::digest(serde_json::to_vec(worker_result).map_err(|_| ApiError::Internal)?);
        let digest_hex: String = digest_bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let digest = format!("sha256:{digest_hex}");
        let runtime_generation = result
            .get("runtime_generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|generation| *generation > 0)
            .ok_or(ApiError::Unavailable)?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_type": 25,
            "object_instance": request.object_instance,
            "runtime_generation": runtime_generation,
            "first_sequence_number": response_first,
            "more_items": worker_result.get("more_items"),
            "includes_last_item": worker_result.get("includes_last_item"),
            "records": typed_records,
            "archive": {
                "appended_records": appended_records,
                "total_records": archive_record_count,
                "durable": true,
                "runtime_generation": runtime_generation
            },
            "response_digest": digest,
        }))
    });
    match time::timeout(Duration::from_secs(40), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn discover_bacnet_point(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetPointDiscoverCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_303
        || request.object_type >= 64
        || request.object_instance > 4_194_303
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet point object identifier",
        ));
    }

    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }

    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Point Discover is available only for BACnet/IP drivers",
            ));
        }
        let result = request_supervisor_bacnet_point_command(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "discover_bacnet_point",
            serde_json::json!({
                "device_instance": request.device_instance,
                "object_type": request.object_type,
                "object_instance": request.object_instance,
                "timeout_ms": 10000
            }),
        )?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_type": request.object_type,
            "object_instance": request.object_instance,
            "worker": result
        }))
    });
    match time::timeout(Duration::from_secs(20), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn discover_bacnet_schedules(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetScheduleDiscoverCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_303 {
        return Err(ApiError::BadRequest("Invalid BACnet Device Instance"));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Schedule Import is available only for BACnet/IP drivers",
            ));
        }
        let result = request_supervisor_bacnet_point_command_with_timeout(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "discover_bacnet_schedules",
            serde_json::json!({
                "device_instance": request.device_instance,
                "timeout_ms": 10000,
                "offset": request.offset,
                "limit": request.limit
            }),
            Duration::from_secs(520),
        )?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "schedule_discovery": result
        }))
    });
    match time::timeout(Duration::from_secs(540), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn read_bacnet_schedule_details(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetScheduleDetailsCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_303
        || request.object_instance > 4_194_303
        || request.exception_offset > 512
        || !(1..=16).contains(&request.exception_limit)
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet Schedule detail bounds",
        ));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Schedule details are available only for BACnet/IP drivers",
            ));
        }
        let result = request_supervisor_bacnet_point_command_with_timeout(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "read_bacnet_schedule_details",
            serde_json::json!({
                "device_instance": request.device_instance,
                "object_instance": request.object_instance,
                "timeout_ms": 10000,
                "exception_offset": request.exception_offset,
                "exception_limit": request.exception_limit
            }),
            Duration::from_secs(20),
        )?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_instance": request.object_instance,
            "schedule_details": result
        }))
    });
    match time::timeout(Duration::from_secs(140), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn import_bacnet_schedule(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetScheduleImportCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [
        &project_id,
        &application_id,
        &station_id,
        &driver_id,
        &request.device_id,
        &request.schedule_id,
    ] {
        validate_id(id)?;
    }
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.calendars.len() > 512 {
        return Err(ApiError::BadRequest("Too many BACnet Calendar candidates"));
    }
    let mut calendar_instances = BTreeSet::new();
    for calendar in &request.calendars {
        validate_id(&calendar.calendar_id)?;
        if calendar.calendar_name.trim().is_empty()
            || calendar.calendar_name.len() > 256
            || calendar.calendar_name.chars().any(char::is_control)
            || calendar.object_instance > 4_194_302
            || calendar
                .description
                .as_ref()
                .is_some_and(|value| value.len() > 4096 || value.chars().any(char::is_control))
            || !calendar_instances.insert(calendar.object_instance)
        {
            return Err(ApiError::BadRequest(
                "Invalid BACnet Calendar import candidate",
            ));
        }
    }
    if request.transaction_id.trim().is_empty()
        || request.transaction_id.len() > 128
        || request
            .transaction_id
            .bytes()
            .any(|byte| byte.is_ascii_control())
        || request.schedule_name.trim().is_empty()
        || request.schedule_name.len() > 256
        || request.schedule_name.chars().any(char::is_control)
        || request.device_instance > 4_194_302
        || request.object_instance > 4_194_302
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet Schedule import command",
        ));
    }

    let supervisor_key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&supervisor_key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let store = command.store.clone();
    let registry = command.registry.clone();
    let actor = principal.subject;
    let transaction_id = request.transaction_id.clone();
    let accepted_schedule_id = request.schedule_id.clone();
    let accepted_calendar_ids = request
        .calendars
        .iter()
        .map(|calendar| calendar.calendar_id.clone())
        .collect::<Vec<_>>();
    let task = task::spawn_blocking(move || {
        const EXCEPTION_PAGE_SIZE: u64 = 16;
        let (generation, snapshot, _) = store
            .load_current(&registry)
            .map_err(|_| ApiError::Conflict)?
            .ok_or(ApiError::Conflict)?;
        if snapshot.project.id != project_id {
            return Err(ApiError::Conflict);
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == application_id)
            .ok_or(ApiError::Conflict)?;
        let document = snapshot
            .stations
            .iter()
            .find(|item| item.application_id == application_id)
            .ok_or(ApiError::Conflict)?;
        let station = document
            .stations
            .iter()
            .find(|item| item.id == station_id)
            .ok_or(ApiError::Conflict)?;
        let driver = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .find(|item| item.id == driver_id)
            .ok_or(ApiError::Conflict)?;
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or(ApiError::Conflict)?;
        if manifest.protocol.0 != "bacnet" {
            return Err(ApiError::BadRequest(
                "Schedule import requires a BACnet driver",
            ));
        }
        let device = driver
            .devices
            .iter()
            .find(|device| device.id == request.device_id)
            .ok_or(ApiError::Conflict)?;
        let configured_device_instance =
            bacnet_device_instance_from_protocol_address(&device.protocol_address);
        if configured_device_instance != Some(request.device_instance) {
            return Err(ApiError::Conflict);
        }

        let read_page = |offset: u64| -> Result<serde_json::Value, ApiError> {
            let response = request_supervisor_bacnet_point_command_with_timeout(
                client.clone(),
                installation_id.clone(),
                project_id.clone(),
                station_id.clone(),
                driver_id.clone(),
                next_supervisor_request_id(),
                "read_bacnet_schedule_details",
                serde_json::json!({
                    "device_instance": request.device_instance,
                    "object_instance": request.object_instance,
                    "timeout_ms": 10000,
                    "exception_offset": offset,
                    "exception_limit": EXCEPTION_PAGE_SIZE
                }),
                Duration::from_secs(20),
            )?;
            Ok(response)
        };

        let first_envelope = read_page(0)?;
        let worker_id = first_envelope
            .get("worker_id")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or(ApiError::Unavailable)?
            .to_owned();
        let runtime_generation = first_envelope
            .get("runtime_generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or(ApiError::Unavailable)?;
        let first = first_envelope
            .get("result")
            .cloned()
            .ok_or(ApiError::Unavailable)?;
        if first
            .get("device_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(request.device_instance))
            || first
                .get("object_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(request.object_instance))
        {
            return Err(ApiError::Conflict);
        }
        let protocol_revision = first
            .get("protocol_revision")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value <= 255)
            .ok_or(ApiError::Unavailable)? as u8;
        let exception_count = first
            .get("exception_count")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value <= 512)
            .ok_or(ApiError::Unavailable)? as u16;
        let default_record = first.get("schedule_default").ok_or(ApiError::Unavailable)?;
        let present_record = first.get("present_value").ok_or(ApiError::Unavailable)?;
        let weekly_record = first.get("weekly_schedule").ok_or(ApiError::Unavailable)?;
        let reference_record = first.get("reference_list").ok_or(ApiError::Unavailable)?;
        let schedule_default = default_record.get("typed_value").cloned();
        let present_value = present_record.get("typed_value").cloned();
        let weekly_schedule = weekly_record.get("typed_value").cloned();
        let reference_list = reference_record.get("typed_value").cloned();
        if protocol_revision >= 4
            && (default_record
                .get("status")
                .and_then(serde_json::Value::as_str)
                != Some("success")
                || schedule_default
                    .as_ref()
                    .is_none_or(serde_json::Value::is_null))
        {
            return Err(ApiError::Unavailable);
        }
        if present_record
            .get("status")
            .and_then(serde_json::Value::as_str)
            != Some("success")
            || present_value
                .as_ref()
                .is_none_or(serde_json::Value::is_null)
        {
            return Err(ApiError::Unavailable);
        }
        if weekly_record
            .get("status")
            .and_then(serde_json::Value::as_str)
            != Some("success")
            || weekly_schedule
                .as_ref()
                .is_none_or(serde_json::Value::is_null)
        {
            return Err(ApiError::Unavailable);
        }
        if reference_record
            .get("status")
            .and_then(serde_json::Value::as_str)
            != Some("success")
            || reference_list
                .as_ref()
                .is_none_or(serde_json::Value::is_null)
        {
            return Err(ApiError::Unavailable);
        }
        let mut exception_events = first
            .get("exception_events")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .ok_or(ApiError::Unavailable)?;
        let mut schedule_pages = vec![first.clone()];
        if !valid_bacnet_schedule_exception_page(&exception_events, 0) {
            return Err(ApiError::Unavailable);
        }
        if first
            .get("exception_offset")
            .and_then(serde_json::Value::as_u64)
            != Some(0)
        {
            return Err(ApiError::Unavailable);
        }
        let mut offset = first
            .get("exception_next_offset")
            .and_then(serde_json::Value::as_u64)
            .ok_or(ApiError::Unavailable)?;
        let mut complete = first
            .get("exception_complete")
            .and_then(serde_json::Value::as_bool)
            .ok_or(ApiError::Unavailable)?;
        if exception_events.len() > usize::from(exception_count)
            || offset != exception_events.len() as u64
            || complete != (offset >= u64::from(exception_count))
        {
            return Err(ApiError::Unavailable);
        }
        while !complete {
            if offset >= u64::from(exception_count) || exception_events.len() >= 512 {
                return Err(ApiError::Unavailable);
            }
            let page_envelope = read_page(offset)?;
            if page_envelope
                .get("worker_id")
                .and_then(serde_json::Value::as_str)
                != Some(worker_id.as_str())
                || page_envelope
                    .get("runtime_generation")
                    .and_then(serde_json::Value::as_u64)
                    != Some(runtime_generation)
            {
                return Err(ApiError::Conflict);
            }
            let page = page_envelope
                .get("result")
                .cloned()
                .ok_or(ApiError::Unavailable)?;
            if page
                .get("device_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(request.device_instance))
                || page
                    .get("object_instance")
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(request.object_instance))
                || page
                    .get("protocol_revision")
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(protocol_revision))
                || page
                    .get("exception_offset")
                    .and_then(serde_json::Value::as_u64)
                    != Some(offset)
                || page
                    .get("exception_count")
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(exception_count))
                || ["schedule_default", "weekly_schedule", "reference_list"]
                    .iter()
                    .any(|field| page.get(*field) != first.get(*field))
            {
                return Err(ApiError::Conflict);
            }
            let page_events = page
                .get("exception_events")
                .and_then(serde_json::Value::as_array)
                .ok_or(ApiError::Unavailable)?;
            let next = page
                .get("exception_next_offset")
                .and_then(serde_json::Value::as_u64)
                .ok_or(ApiError::Unavailable)?;
            let next_complete = page
                .get("exception_complete")
                .and_then(serde_json::Value::as_bool)
                .ok_or(ApiError::Unavailable)?;
            if page_events.is_empty()
                || !valid_bacnet_schedule_exception_page(page_events, offset)
                || next <= offset
                || next != offset + page_events.len() as u64
                || next > u64::from(exception_count)
                || next_complete != (next >= u64::from(exception_count))
            {
                return Err(ApiError::Unavailable);
            }
            exception_events.extend(page_events.iter().cloned());
            schedule_pages.push(page);
            offset = next;
            complete = next_complete;
        }
        if exception_events.len() != usize::from(exception_count) {
            return Err(ApiError::Unavailable);
        }
        let first_exception_value = exception_events
            .iter()
            .find_map(|event| event.get("typed_value"));
        let reference_asn_types = reference_list
            .as_ref()
            .map(bacnet_schedule_reference_property_asn_types)
            .unwrap_or_default();
        let inferred = infer_bacnet_schedule_value_kind_with_references(
            schedule_default.as_ref(),
            present_value.as_ref(),
            &reference_asn_types,
            weekly_schedule.as_ref(),
            first_exception_value,
            reference_list.is_some(),
        );
        let component_kind = match inferred.value_kind {
            InferredBacnetScheduleValueKind::Boolean => {
                BacnetScheduleComponentKind::BooleanSchedule
            }
            InferredBacnetScheduleValueKind::Numeric => {
                BacnetScheduleComponentKind::NumericSchedule
            }
            InferredBacnetScheduleValueKind::Enumerated => {
                BacnetScheduleComponentKind::EnumSchedule
            }
            InferredBacnetScheduleValueKind::String => BacnetScheduleComponentKind::StringSchedule,
            InferredBacnetScheduleValueKind::Date
            | InferredBacnetScheduleValueKind::Time
            | InferredBacnetScheduleValueKind::ObjectIdentifier
            | InferredBacnetScheduleValueKind::Unknown => {
                return Err(ApiError::BadRequest(
                    "BACnet Schedule value type is not matchable",
                ));
            }
        };
        for value in [schedule_default.as_ref(), present_value.as_ref()]
            .into_iter()
            .flatten()
        {
            let primitive = BacnetSchedulePrimitiveValue::from_worker_value(value)
                .map_err(|_| ApiError::BadRequest("Invalid BACnet Schedule primitive value"))?;
            let primitive = normalize_schedule_primitive_value(component_kind, primitive)
                .map_err(|_| ApiError::BadRequest("Invalid BACnet Schedule primitive value"))?;
            if !schedule_value_matches_component(component_kind, &primitive) {
                return Err(ApiError::BadRequest(
                    "BACnet Schedule primitive does not match inferred component type",
                ));
            }
        }
        let mut schedule_accumulator = BacnetScheduleDetailsAccumulator::new(
            BacnetScheduleImportBinding {
                device_instance: request.device_instance,
                object_type: 17,
                object_instance: request.object_instance,
            },
            request.schedule_id.clone(),
            component_kind,
            request.schedule_name.clone(),
            None,
        )
        .map_err(|_| ApiError::BadRequest("Invalid BACnet Schedule import identity"))?;
        for page in &schedule_pages {
            schedule_accumulator
                .push_worker_page(page)
                .map_err(|_| ApiError::BadRequest("Invalid BACnet Schedule typed value page"))?;
        }
        let typed_record = schedule_accumulator
            .finish()
            .map_err(|_| ApiError::BadRequest("Incomplete BACnet Schedule typed import"))?;
        if typed_record.exception_schedule_count != u32::from(exception_count) {
            return Err(ApiError::Conflict);
        }
        let value_kind = match component_kind {
            BacnetScheduleComponentKind::BooleanSchedule => BacnetScheduleValueKind::Boolean,
            BacnetScheduleComponentKind::NumericSchedule => BacnetScheduleValueKind::Numeric,
            BacnetScheduleComponentKind::EnumSchedule => BacnetScheduleValueKind::Enumerated,
            BacnetScheduleComponentKind::StringSchedule => BacnetScheduleValueKind::String,
            BacnetScheduleComponentKind::Calendar => {
                return Err(ApiError::BadRequest(
                    "Calendar cannot be imported as a Schedule",
                ));
            }
        };
        let schedule = BacnetSchedule {
            id: request.schedule_id,
            origin: BacnetScheduleOrigin::DeviceImport,
            name: request.schedule_name,
            revision: 1,
            driver_id: driver_id.clone(),
            device_id: request.device_id,
            device_instance: request.device_instance,
            object_instance: request.object_instance,
            protocol_revision,
            value_kind,
            schedule_default,
            present_value,
            weekly_schedule,
            exception_count,
            exception_events,
            reference_list,
            wire_program: None,
        };
        let mut calendars: Vec<BacnetCalendar> = Vec::with_capacity(request.calendars.len());
        for candidate in &request.calendars {
            let mut accumulator = BacnetCalendarImportAccumulator::new(
                BacnetScheduleImportBinding {
                    device_instance: request.device_instance,
                    object_type: 6,
                    object_instance: candidate.object_instance,
                },
                candidate.calendar_name.clone(),
                candidate.description.clone(),
            )
            .map_err(|_| ApiError::BadRequest("Invalid BACnet Calendar import identity"))?;
            let mut offset = 0u32;
            let mut complete = false;
            for _ in 0..=32 {
                let envelope = request_supervisor_bacnet_point_command_with_timeout(
                    client.clone(),
                    installation_id.clone(),
                    project_id.clone(),
                    station_id.clone(),
                    driver_id.clone(),
                    next_supervisor_request_id(),
                    "read_bacnet_calendar_details",
                    serde_json::json!({
                        "device_instance": request.device_instance,
                        "object_instance": candidate.object_instance,
                        "timeout_ms": 10000,
                        "offset": offset,
                        "limit": 16
                    }),
                    Duration::from_secs(20),
                )?;
                if envelope
                    .get("worker_id")
                    .and_then(serde_json::Value::as_str)
                    != Some(worker_id.as_str())
                    || envelope
                        .get("runtime_generation")
                        .and_then(serde_json::Value::as_u64)
                        != Some(runtime_generation)
                {
                    return Err(ApiError::Conflict);
                }
                let page = envelope.get("result").ok_or(ApiError::Unavailable)?;
                complete = accumulator
                    .push_worker_page(page)
                    .map_err(|_| ApiError::Unavailable)?;
                if complete {
                    break;
                }
                offset = page
                    .get("entry_next_offset")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|next| *next > offset && *next <= 512)
                    .ok_or(ApiError::Unavailable)?;
            }
            if !complete {
                return Err(ApiError::Unavailable);
            }
            let imported = accumulator.finish().map_err(|_| ApiError::Unavailable)?;
            let entries = imported
                .entries
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "value_type": "calendar_entry",
                        "value": entry.to_worker_value()
                    })
                })
                .collect();
            calendars.push(BacnetCalendar {
                id: candidate.calendar_id.clone(),
                origin: BacnetCalendarOrigin::DeviceImport,
                name: imported.object_name,
                revision: 1,
                driver_id: driver_id.clone(),
                device_id: schedule.device_id.clone(),
                device_instance: request.device_instance,
                object_instance: candidate.object_instance,
                description: imported.description,
                entries,
            });
        }
        let accepted = BacnetScheduleCalendarAcceptanceBatch {
            project_id: project_id.clone(),
            application_id: application_id.clone(),
            station_id: station_id.clone(),
            driver_id: driver_id.clone(),
            device_id: schedule.device_id.clone(),
            expected_generation: generation,
            expected_application_revision: application.revision,
            expected_document_revision: document.revision,
            expected_station_revision: station.revision,
            calendars,
            schedules: vec![schedule],
        };
        store
            .accept_bacnet_schedule_calendar_batch(&transaction_id, &accepted, &actor, &registry)
            .map_err(|_| ApiError::Conflict)
    });
    match time::timeout(Duration::from_secs(1800), task).await {
        Ok(Ok(Ok(manifest))) => Ok(Json(serde_json::json!({
            "accepted": true,
            "schedule_id": accepted_schedule_id,
            "calendar_ids": accepted_calendar_ids,
            "generation": manifest.transaction_id
        }))),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn import_bacnet_calendar(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetCalendarImportCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [
        &project_id,
        &application_id,
        &station_id,
        &driver_id,
        &request.device_id,
        &request.calendar_id,
    ] {
        validate_id(id)?;
    }
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.transaction_id.trim().is_empty()
        || request.transaction_id.len() > 128
        || request
            .transaction_id
            .bytes()
            .any(|byte| byte.is_ascii_control())
        || request.calendar_name.trim().is_empty()
        || request.calendar_name.len() > 256
        || request.calendar_name.chars().any(char::is_control)
        || request.device_instance > 4_194_302
        || request.object_instance > 4_194_302
        || request
            .description
            .as_ref()
            .is_some_and(|value| value.len() > 4096 || value.chars().any(char::is_control))
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet Calendar import command",
        ));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let store = command.store.clone();
    let registry = command.registry.clone();
    let actor = principal.subject;
    let transaction_id = request.transaction_id.clone();
    let accepted_calendar_id = request.calendar_id.clone();
    let task = task::spawn_blocking(move || {
        let (generation, snapshot, _) = store
            .load_current(&registry)
            .map_err(|_| ApiError::Conflict)?
            .ok_or(ApiError::Conflict)?;
        if snapshot.project.id != project_id {
            return Err(ApiError::Conflict);
        }
        let application = snapshot
            .project
            .applications
            .iter()
            .find(|item| item.id == application_id)
            .ok_or(ApiError::Conflict)?;
        let document = snapshot
            .stations
            .iter()
            .find(|item| item.application_id == application_id)
            .ok_or(ApiError::Conflict)?;
        let station = document
            .stations
            .iter()
            .find(|item| item.id == station_id)
            .ok_or(ApiError::Conflict)?;
        let driver = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .find(|item| item.id == driver_id)
            .ok_or(ApiError::Conflict)?;
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version)
            .ok_or(ApiError::Conflict)?;
        if manifest.protocol.0 != "bacnet" {
            return Err(ApiError::BadRequest(
                "Calendar import requires a BACnet driver",
            ));
        }
        let device = driver
            .devices
            .iter()
            .find(|item| item.id == request.device_id)
            .ok_or(ApiError::Conflict)?;
        if bacnet_device_instance_from_protocol_address(&device.protocol_address)
            != Some(request.device_instance)
        {
            return Err(ApiError::Conflict);
        }
        let mut accumulator = BacnetCalendarImportAccumulator::new(
            BacnetScheduleImportBinding {
                device_instance: request.device_instance,
                object_type: 6,
                object_instance: request.object_instance,
            },
            request.calendar_name.clone(),
            request.description.clone(),
        )
        .map_err(|_| ApiError::BadRequest("Invalid BACnet Calendar import identity"))?;
        let mut offset = 0u32;
        let mut worker_id: Option<String> = None;
        let mut runtime_generation: Option<u64> = None;
        let mut complete = false;
        for _ in 0..=32 {
            let envelope = request_supervisor_bacnet_point_command_with_timeout(
                client.clone(),
                installation_id.clone(),
                project_id.clone(),
                station_id.clone(),
                driver_id.clone(),
                next_supervisor_request_id(),
                "read_bacnet_calendar_details",
                serde_json::json!({
                    "device_instance": request.device_instance,
                    "object_instance": request.object_instance,
                    "timeout_ms": 10000,
                    "offset": offset,
                    "limit": 16
                }),
                Duration::from_secs(20),
            )?;
            let current_worker = envelope
                .get("worker_id")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or(ApiError::Unavailable)?;
            let current_generation = envelope
                .get("runtime_generation")
                .and_then(serde_json::Value::as_u64)
                .filter(|value| *value > 0)
                .ok_or(ApiError::Unavailable)?;
            if worker_id
                .as_deref()
                .is_some_and(|value| value != current_worker)
                || runtime_generation.is_some_and(|value| value != current_generation)
            {
                return Err(ApiError::Conflict);
            }
            worker_id.get_or_insert_with(|| current_worker.to_owned());
            runtime_generation.get_or_insert(current_generation);
            let page = envelope.get("result").ok_or(ApiError::Unavailable)?;
            complete = accumulator
                .push_worker_page(page)
                .map_err(|_| ApiError::Unavailable)?;
            if complete {
                break;
            }
            offset = page
                .get("entry_next_offset")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .filter(|next| *next > offset && *next <= 512)
                .ok_or(ApiError::Unavailable)?;
        }
        if !complete {
            return Err(ApiError::Unavailable);
        }
        let imported = accumulator.finish().map_err(|_| ApiError::Unavailable)?;
        let entries = imported
            .entries
            .iter()
            .map(|entry| {
                serde_json::json!({
                    "value_type": "calendar_entry",
                    "value": entry.to_worker_value()
                })
            })
            .collect();
        let calendar = BacnetCalendar {
            id: request.calendar_id,
            origin: BacnetCalendarOrigin::DeviceImport,
            name: imported.object_name,
            revision: 1,
            driver_id: driver_id.clone(),
            device_id: request.device_id.clone(),
            device_instance: request.device_instance,
            object_instance: request.object_instance,
            description: imported.description,
            entries,
        };
        let accepted = BacnetScheduleCalendarAcceptanceBatch {
            project_id: project_id.clone(),
            application_id: application_id.clone(),
            station_id: station_id.clone(),
            driver_id: driver_id.clone(),
            device_id: request.device_id,
            expected_generation: generation,
            expected_application_revision: application.revision,
            expected_document_revision: document.revision,
            expected_station_revision: station.revision,
            calendars: vec![calendar],
            schedules: Vec::new(),
        };
        store
            .accept_bacnet_schedule_calendar_batch(&transaction_id, &accepted, &actor, &registry)
            .map_err(|_| ApiError::Conflict)
    });
    match time::timeout(Duration::from_secs(1800), task).await {
        Ok(Ok(Ok(manifest))) => Ok(Json(serde_json::json!({
            "accepted": true,
            "calendar_id": accepted_calendar_id,
            "generation": manifest.transaction_id
        }))),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn read_bacnet_calendar_details(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetCalendarDetailsCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_303
        || request.object_instance > 4_194_303
        || request.offset > 512
        || !(1..=16).contains(&request.limit)
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet Calendar detail bounds",
        ));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Calendar details are available only for BACnet/IP drivers",
            ));
        }
        let result = request_supervisor_bacnet_point_command_with_timeout(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "read_bacnet_calendar_details",
            serde_json::json!({
                "device_instance": request.device_instance,
                "object_instance": request.object_instance,
                "timeout_ms": 10000,
                "offset": request.offset,
                "limit": request.limit
            }),
            Duration::from_secs(120),
        )?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_instance": request.object_instance,
            "calendar_details": result
        }))
    });
    match time::timeout(Duration::from_secs(35), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn discover_bacnet_point_facets(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetPointDiscoverCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_303
        || request.object_type >= 64
        || request.object_instance > 4_194_303
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet point object identifier",
        ));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Point Facets is available only for BACnet/IP drivers",
            ));
        }
        let result = request_supervisor_bacnet_point_command(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "discover_bacnet_point_facets",
            serde_json::json!({
                "device_instance": request.device_instance,
                "object_type": request.object_type,
                "object_instance": request.object_instance,
                "timeout_ms": 10000
            }),
        )?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_type": request.object_type,
            "object_instance": request.object_instance,
            "worker": result
        }))
    });
    match time::timeout(Duration::from_secs(20), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn discover_bacnet_point_array_elements(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetPointArrayDiscoverCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_303
        || request.object_type >= 64
        || request.object_instance > 4_194_303
        || request.property_id > 4_194_303
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet point object identifier",
        ));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Point Array Elements is available only for BACnet/IP drivers",
            ));
        }
        let result = request_supervisor_bacnet_point_command(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "discover_bacnet_point_array_elements",
            serde_json::json!({
                "device_instance": request.device_instance,
                "object_type": request.object_type,
                "object_instance": request.object_instance,
                "property_id": request.property_id,
                "timeout_ms": 10000
            }),
        )?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_type": request.object_type,
            "object_instance": request.object_instance,
                "property_id": request.property_id,
            "worker": result
        }))
    });
    match time::timeout(Duration::from_secs(20), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

const STATION_HISTORY_EVENT_RETRY_INTERVAL: Duration = Duration::from_millis(100);
const STATION_HISTORY_MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const STATION_HISTORY_MAX_RECORD_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StationHistorySampleRecord {
    project_id: String,
    application_id: String,
    station_id: String,
    history_id: String,
    point_id: String,
    station_generation: u64,
    point_generation: u64,
    point_sequence: u64,
    #[serde(default)]
    publication_event_id: u64,
    quality: String,
    value: serde_json::Value,
    source_timestamp_ns: Option<u64>,
    receive_timestamp_ns: u64,
    server_timestamp_ns: u64,
    source_id: String,
    status_flags: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StationHistorySampleEnvelope {
    record: StationHistorySampleRecord,
    sha256: String,
}

struct StationHistorySampleWriter {
    file: File,
    identity: (String, String, String, String, String),
    last_sample: Option<(u64, u64)>,
    last_publication_event_id: u64,
    file_bytes: u64,
}

impl StationHistorySampleWriter {
    fn open(
        path: &std::path::Path,
        identity: (String, String, String, String, String),
    ) -> io::Result<Self> {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Station History path has no parent",
            )
        })?;
        fs::create_dir_all(parent)?;
        let parent_meta = fs::symlink_metadata(parent)?;
        if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station History directory must not be a symlink",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            if parent_meta.uid() != unsafe { libc::geteuid() } {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station History directory must be owned by the AVIC service account",
                ));
            }
            if parent_meta.mode() & 0o077 != 0 {
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
            }
        }
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station History archive must be a regular file",
                ));
            }
        }
        let mut options = OpenOptions::new();
        options.create(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        #[cfg(windows)]
        {
            // Open the reparse point itself instead of following a substituted
            // symlink/junction between metadata validation and open.
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000);
        }
        let mut file = options.open(path).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Station History archive open failed: {error}"),
            )
        })?;
        let opened_metadata = file.metadata()?;
        if !opened_metadata.is_file() || opened_metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Station History archive handle is not a regular file",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let metadata = file.metadata()?;
            if metadata.uid() != unsafe { libc::geteuid() } {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Station History archive must be owned by the AVIC service account",
                ));
            }
            if metadata.mode() & 0o077 != 0 {
                file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
        }
        file.lock_exclusive().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Station History archive lock failed: {error}"),
            )
        })?;
        let mut file_bytes = file.metadata()?.len();
        if file_bytes > STATION_HISTORY_MAX_FILE_BYTES {
            let _ = FileExt::unlock(&file);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Station History archive is too large",
            ));
        }
        let mut contents = String::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_string(&mut contents)?;
        // A crash may leave only the final JSONL record incomplete. Preserve
        // every newline-terminated, checksum-verified record and truncate only
        // that unterminated tail; a malformed complete line remains fail-closed.
        if !contents.is_empty() && !contents.ends_with('\n') {
            let valid_len = contents.rfind('\n').map_or(0, |index| index + 1);
            file.set_len(valid_len as u64)?;
            file.sync_all()?;
            file_bytes = valid_len as u64;
            contents.truncate(valid_len);
        }
        let mut last_sample = None;
        let mut last_publication_event_id = 0;
        for (index, line) in contents.lines().enumerate() {
            let envelope: StationHistorySampleEnvelope =
                serde_json::from_str(line).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("corrupt Station History line {}", index + 1),
                    )
                })?;
            let encoded = serde_json::to_vec(&envelope.record).map_err(io::Error::other)?;
            let digest = Sha256::digest(encoded);
            let expected = digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            if expected != envelope.sha256 {
                let _ = FileExt::unlock(&file);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Station History checksum mismatch",
                ));
            }
            let record = &envelope.record;
            if (
                record.project_id.as_str(),
                record.application_id.as_str(),
                record.station_id.as_str(),
                record.history_id.as_str(),
                record.point_id.as_str(),
            ) != (
                identity.0.as_str(),
                identity.1.as_str(),
                identity.2.as_str(),
                identity.3.as_str(),
                identity.4.as_str(),
            ) {
                let _ = FileExt::unlock(&file);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Station History archive identity mismatch",
                ));
            }
            last_sample = Some((record.station_generation, record.point_sequence));
            if record.publication_event_id == 0 {
                // Pre-WAL archives did not carry a Runtime event cursor. They
                // remain readable, but no legacy record may follow a WAL record.
                if last_publication_event_id != 0 {
                    let _ = FileExt::unlock(&file);
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "legacy Station History record follows a WAL cursor",
                    ));
                }
            } else {
                if record.publication_event_id <= last_publication_event_id {
                    let _ = FileExt::unlock(&file);
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Station History publication cursor is not monotonic",
                    ));
                }
                last_publication_event_id = record.publication_event_id;
            }
        }
        file.seek(SeekFrom::End(0))?;
        Ok(Self {
            file,
            identity,
            last_sample,
            last_publication_event_id,
            file_bytes,
        })
    }

    fn last_publication_event_id(&self) -> u64 {
        self.last_publication_event_id
    }

    fn append(&mut self, record: StationHistorySampleRecord) -> io::Result<bool> {
        if (
            record.project_id.as_str(),
            record.application_id.as_str(),
            record.station_id.as_str(),
            record.history_id.as_str(),
            record.point_id.as_str(),
        ) != (
            self.identity.0.as_str(),
            self.identity.1.as_str(),
            self.identity.2.as_str(),
            self.identity.3.as_str(),
            self.identity.4.as_str(),
        ) || record.station_generation == 0
            || record.point_generation != record.station_generation
            || record.point_sequence == 0
            || record.publication_event_id == 0
            || record.publication_event_id <= self.last_publication_event_id
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Station History sample identity",
            ));
        }
        if let Some((generation, sequence)) = self.last_sample {
            if record.station_generation < generation
                || (record.station_generation == generation && record.point_sequence < sequence)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Station History Point sequence moved backwards",
                ));
            }
        }
        // Equal Point sequences can still be distinct accepted Runtime
        // publications. Persist their event cursor instead of silently
        // advancing the collector past a cursor that the archive cannot recover.
        let bytes = serde_json::to_vec(&record).map_err(io::Error::other)?;
        if bytes.len() > STATION_HISTORY_MAX_RECORD_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Station History sample is too large",
            ));
        }
        let digest = Sha256::digest(&bytes);
        let envelope = StationHistorySampleEnvelope {
            record: record.clone(),
            sha256: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        };
        let mut line = serde_json::to_vec(&envelope).map_err(io::Error::other)?;
        line.push(b'\n');
        let next_size = self
            .file_bytes
            .checked_add(line.len() as u64)
            .ok_or_else(|| io::Error::other("Station History archive size overflow"))?;
        if next_size > STATION_HISTORY_MAX_FILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Station History archive limit reached",
            ));
        }
        // Do not use append-only access: Windows must retain permission to
        // truncate a torn final record during recovery. The exclusive file lock
        // serializes writers, so seeking to EOF preserves append semantics.
        self.file.seek(SeekFrom::End(0))?;
        self.file.write_all(&line)?;
        self.file.sync_all()?;
        self.file_bytes = next_size;
        self.last_sample = Some((record.station_generation, record.point_sequence));
        self.last_publication_event_id = record.publication_event_id;
        Ok(true)
    }
}

fn station_history_archive_path(
    root: &std::path::Path,
    key: &RuntimeStationKey,
    history_id: &str,
) -> PathBuf {
    root.join("station-history").join(format!(
        "{}-{}-{}-{}.points.jsonl",
        history_archive_component(&key.project_id),
        history_archive_component(&key.application_id),
        history_archive_component(&key.station_id),
        history_archive_component(history_id),
    ))
}

async fn retire_station_history_consumer(
    state: &ApiState,
    key: &RuntimeStationKey,
    history_id: &str,
) {
    let Ok(Some(runtime_entry)) = state.runtimes.get(key) else {
        return;
    };
    let client = runtime_entry.client.clone();
    let consumer_id = format!("station-history:{history_id}");
    let _ = task::spawn_blocking(move || {
        client.unregister_point_publication_consumer(consumer_id, Duration::from_secs(2))
    })
    .await;
}

fn start_station_history_collector(
    state: ApiState,
    store: TransactionalEngineeringStore,
    key: RuntimeStationKey,
    history_id: String,
    archive_path: PathBuf,
) {
    let collector_key = (key.clone(), history_id.clone());
    if let Ok(mut active) = state.history_collectors.lock() {
        if !active.insert(collector_key.clone()) {
            return;
        }
    } else {
        return;
    }
    let active_collectors = state.history_collectors.clone();
    tokio::spawn(async move {
        let mut writer: Option<StationHistorySampleWriter> = None;
        // The archive stores the last successfully synced Runtime event ID.
        // Recover it before reading the WAL so an API restart resumes after the
        // last durable sample rather than replaying the entire Station history.
        let mut event_cursor = 0u64;
        loop {
            let station_id = key.station_id.clone();
            let load_store = store.clone();
            let manager =
                task::spawn_blocking(move || load_store.load_station_history_manager(&station_id))
                    .await;
            let manager = match manager {
                Ok(Ok(manager)) => manager,
                _ => {
                    time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
                    continue;
                }
            };
            let Some(descriptor) = manager.histories().get(&history_id).cloned() else {
                retire_station_history_consumer(&state, &key, &history_id).await;
                break;
            };
            if !descriptor.enabled || descriptor.generation != manager.generation {
                retire_station_history_consumer(&state, &key, &history_id).await;
                break;
            }

            let runtime_entry = state.runtimes.get(&key).ok().flatten();
            let Some(runtime_entry) = runtime_entry else {
                time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
                continue;
            };
            if runtime_entry
                .expected_generation
                .is_some_and(|generation| generation != descriptor.generation)
            {
                time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
                continue;
            }
            if writer.is_none() {
                let identity = (
                    key.project_id.clone(),
                    key.application_id.clone(),
                    key.station_id.clone(),
                    history_id.clone(),
                    descriptor.point_id.clone(),
                );
                match StationHistorySampleWriter::open(&archive_path, identity) {
                    Ok(opened) => {
                        event_cursor = event_cursor.max(opened.last_publication_event_id());
                        writer = Some(opened);
                    }
                    Err(_) => {
                        time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
                        continue;
                    }
                }
            }
            let client = runtime_entry.client.clone();
            let consumer_id = format!("station-history:{history_id}");
            let register_client = client.clone();
            let register_consumer_id = consumer_id.clone();
            let archive_cursor = event_cursor;
            let registered = task::spawn_blocking(move || {
                register_client.register_point_publication_consumer(
                    register_consumer_id,
                    archive_cursor,
                    Duration::from_secs(2),
                )
            })
            .await;
            let registered_cursor = match registered {
                Ok(Ok(cursor)) if cursor <= event_cursor => cursor,
                // An acknowledgement ahead of the durable archive would skip
                // samples. Stop and require explicit reconciliation.
                Ok(Ok(_)) => break,
                _ => {
                    time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
                    continue;
                }
            };
            if registered_cursor < event_cursor {
                let ack_client = client.clone();
                let ack_consumer_id = consumer_id.clone();
                let ack_result = task::spawn_blocking(move || {
                    ack_client.acknowledge_point_publications(
                        ack_consumer_id,
                        event_cursor,
                        Duration::from_secs(2),
                    )
                })
                .await;
                if !matches!(ack_result, Ok(Ok(()))) {
                    time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
                    continue;
                }
            }
            let publications = task::spawn_blocking(move || {
                client.point_publications_since(event_cursor, 4096, Duration::from_secs(2))
            })
            .await;
            let events = match publications {
                Ok(Ok(events)) => events,
                Ok(Err(StationDataPlaneError::PublicationCursorExpired)) => {
                    // Never silently jump over lost publications. Stop this collector;
                    // the caller must reconcile the Station History stream explicitly.
                    break;
                }
                _ => {
                    time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
                    continue;
                }
            };
            if events.is_empty() {
                time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
                continue;
            }
            let mut processed_cursor = event_cursor;
            let mut batch_complete = true;
            for event in events {
                if event.point_id != descriptor.point_id {
                    processed_cursor = event.event_id;
                    continue;
                }
                let point = event.point;
                if point.generation != descriptor.generation || point.sequence == 0 {
                    processed_cursor = event.event_id;
                    continue;
                }
                let quality = match point.quality {
                    PointQuality::Good => "good",
                    PointQuality::Uncertain => "uncertain",
                    PointQuality::Bad => "bad",
                    PointQuality::CommLost => "comm_lost",
                };
                let record = StationHistorySampleRecord {
                    project_id: key.project_id.clone(),
                    application_id: key.application_id.clone(),
                    station_id: key.station_id.clone(),
                    history_id: history_id.clone(),
                    point_id: descriptor.point_id.clone(),
                    station_generation: descriptor.generation,
                    point_generation: point.generation,
                    point_sequence: point.sequence,
                    publication_event_id: event.event_id,
                    quality: quality.to_owned(),
                    value: point.value,
                    source_timestamp_ns: point.source_timestamp_ns,
                    receive_timestamp_ns: point.receive_timestamp_ns,
                    server_timestamp_ns: point.server_timestamp_ns,
                    source_id: point.source_id,
                    status_flags: point.status_flags,
                };
                if writer
                    .as_mut()
                    .is_some_and(|archive| archive.append(record).is_err())
                {
                    writer = None;
                    batch_complete = false;
                    break;
                }
                processed_cursor = event.event_id;
            }
            if batch_complete {
                if processed_cursor > event_cursor {
                    let ack_client = runtime_entry.client.clone();
                    let ack_consumer_id = consumer_id.clone();
                    let ack_result = task::spawn_blocking(move || {
                        ack_client.acknowledge_point_publications(
                            ack_consumer_id,
                            processed_cursor,
                            Duration::from_secs(2),
                        )
                    })
                    .await;
                    if !matches!(ack_result, Ok(Ok(()))) {
                        time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
                        continue;
                    }
                }
                event_cursor = processed_cursor;
            } else {
                time::sleep(STATION_HISTORY_EVENT_RETRY_INTERVAL).await;
            }
        }
        if let Ok(mut active) = active_collectors.lock() {
            active.remove(&collector_key);
        }
    });
}

fn start_station_history_recovery_service(state: ApiState, store: TransactionalEngineeringStore) {
    tokio::spawn(async move {
        loop {
            let keys = state.runtimes.keys().unwrap_or_default();
            for key in keys {
                let station_id = key.station_id.clone();
                let load_store = store.clone();
                let manager = task::spawn_blocking(move || {
                    load_store.load_station_history_manager(&station_id)
                })
                .await;
                let Ok(Ok(manager)) = manager else {
                    continue;
                };

                // The Station History manager is authoritative for consumer
                // lifetime. Retire durable ACK registrations for histories
                // that were disabled or deleted while the API was offline.
                if let Ok(Some(runtime_entry)) = state.runtimes.get(&key) {
                    let enabled_consumers: BTreeSet<String> = manager
                        .histories()
                        .values()
                        .filter(|item| item.enabled && item.generation == manager.generation)
                        .map(|item| format!("station-history:{}", item.history_id))
                        .collect();
                    let list_client = runtime_entry.client.clone();
                    let consumers = task::spawn_blocking(move || {
                        list_client.point_publication_consumers(Duration::from_secs(2))
                    })
                    .await;
                    if let Ok(Ok(consumers)) = consumers {
                        for (consumer_id, _) in consumers {
                            if consumer_id.starts_with("station-history:")
                                && !enabled_consumers.contains(&consumer_id)
                            {
                                let unregister_client = runtime_entry.client.clone();
                                let _ = task::spawn_blocking(move || {
                                    unregister_client.unregister_point_publication_consumer(
                                        consumer_id,
                                        Duration::from_secs(2),
                                    )
                                })
                                .await;
                            }
                        }
                    }
                }

                for descriptor in manager
                    .histories()
                    .values()
                    .filter(|item| item.enabled && item.generation == manager.generation)
                {
                    let path = station_history_archive_path(
                        store.root_dir(),
                        &key,
                        &descriptor.history_id,
                    );
                    start_station_history_collector(
                        state.clone(),
                        store.clone(),
                        key.clone(),
                        descriptor.history_id.clone(),
                        path,
                    );
                }
            }
            time::sleep(Duration::from_secs(2)).await;
        }
    });
}

async fn create_station_history(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id)): Path<(String, String, String)>,
    Json(request): Json<CreateStationHistoryCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [
        &project_id,
        &application_id,
        &station_id,
        &request.history_id,
        &request.point_id,
    ] {
        validate_id(id)?;
    }
    if !principal.scopes.contains(HISTORY_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    for value in [
        &request.transaction_id,
        &request.expected_parent_transaction,
    ] {
        if value.trim().is_empty()
            || value.len() > 128
            || value.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(ApiError::BadRequest(
                "Invalid Station History transaction identity",
            ));
        }
    }

    let store = command.store.clone();
    let collector_store = command.store.clone();
    let registry = command.registry.clone();
    let transaction_id = request.transaction_id;
    let expected_parent = request.expected_parent_transaction;
    let history_id = request.history_id;
    let point_id = request.point_id;
    let station = station_id.clone();
    let task = task::spawn_blocking(move || {
        let (manifest, descriptor) = store
            .create_station_history(
                &transaction_id,
                &expected_parent,
                &station,
                &history_id,
                &point_id,
                &registry,
            )
            .map_err(|_| ApiError::Conflict)?;
        Ok::<_, ApiError>((manifest.transaction_id, descriptor))
    });

    match time::timeout(Duration::from_secs(10), task).await {
        Ok(Ok(Ok((generation, descriptor)))) => {
            let key = RuntimeStationKey {
                project_id: project_id.clone(),
                application_id: application_id.clone(),
                station_id: station_id.clone(),
            };
            let archive_path = station_history_archive_path(
                collector_store.root_dir(),
                &key,
                &descriptor.history_id,
            );
            start_station_history_collector(
                state,
                collector_store,
                key,
                descriptor.history_id.clone(),
                archive_path,
            );
            Ok(Json(serde_json::json!({
                "project_id": project_id,
                "application_id": application_id,
                "station_id": station_id,
                "history": descriptor,
                "transaction_id": generation,
                "persisted": true,
                "runtime_collection": "scheduled"
            })))
        }
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn read_station_history_samples(
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, history_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Query(query): Query<StationHistoryRecordsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [&project_id, &application_id, &station_id, &history_id] {
        validate_id(id)?;
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if !principal.scopes.contains(RUNTIME_READ_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    let limit = query.limit.unwrap_or(500);
    if limit == 0 || limit > 10_000 {
        return Err(ApiError::BadRequest(
            "Station History limit must be 1..=10000",
        ));
    }
    let key = RuntimeStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let path = station_history_archive_path(command.store.root_dir(), &key, &history_id);
    let identity = (
        project_id.clone(),
        application_id.clone(),
        station_id.clone(),
        history_id.clone(),
    );
    let task = task::spawn_blocking(move || read_station_history_archive(&path, &identity, limit));
    match time::timeout(READ_TIMEOUT, task).await {
        Ok(Ok(Ok(records))) => {
            let count = records.len();
            Ok(Json(serde_json::json!({
                "project_id": project_id,
                "application_id": application_id,
                "station_id": station_id,
                "history_id": history_id,
                "records": records,
                "count": count
            })))
        }
        Ok(Ok(Err(_))) => Err(ApiError::Unavailable),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

fn read_station_history_archive(
    path: &std::path::Path,
    identity: &(String, String, String, String),
    limit: usize,
) -> io::Result<Vec<StationHistorySampleRecord>> {
    let mut file = match OpenOptions::new().read(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    file.lock_shared()?;
    let result = (|| {
        let size = file.metadata()?.len();
        if size > STATION_HISTORY_MAX_FILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Station History archive is too large",
            ));
        }
        let mut contents = String::new();
        file.read_to_string(&mut contents)?;
        let mut records = Vec::new();
        for (index, line) in contents.lines().enumerate() {
            let envelope: StationHistorySampleEnvelope =
                serde_json::from_str(line).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("corrupt Station History line {}", index + 1),
                    )
                })?;
            let encoded = serde_json::to_vec(&envelope.record).map_err(io::Error::other)?;
            let digest = Sha256::digest(encoded);
            let expected = digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            if expected != envelope.sha256 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Station History checksum mismatch",
                ));
            }
            if (
                envelope.record.project_id.as_str(),
                envelope.record.application_id.as_str(),
                envelope.record.station_id.as_str(),
                envelope.record.history_id.as_str(),
            ) != (
                identity.0.as_str(),
                identity.1.as_str(),
                identity.2.as_str(),
                identity.3.as_str(),
            ) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Station History identity mismatch",
                ));
            }
            records.push(envelope.record);
        }
        records.reverse();
        records.truncate(limit);
        Ok(records)
    })();
    let unlock = FileExt::unlock(&file);
    match (result, unlock) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Ok(records), Ok(())) => Ok(records),
    }
}

fn history_archive_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len() * 2);
    for byte in value.as_bytes() {
        use std::fmt::Write as _;
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

async fn import_bacnet_history(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetHistoryImportCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_303
        || !matches!(request.object_type, 20 | 25 | 27)
        || request.object_instance > 4_194_302
        || request.first_sequence == 0
        || request.count == 0
        || request.count > 512
        || request
            .range_mode
            .as_deref()
            .is_some_and(|mode| mode != "sequence" && mode != "time")
        || request.reference_time.is_some_and(|time| !time.is_valid())
    {
        return Err(ApiError::BadRequest("Invalid BACnet History Import range"));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "History Import is available only for BACnet drivers",
            ));
        }
        let archive_path = store.root_dir().join("station-history").join(format!(
            "{}-{}-{}-{}.jsonl",
            history_archive_component(&project_id),
            history_archive_component(&application_id),
            history_archive_component(&station_id),
            history_archive_component(&driver_id)
        ));
        let (mut archive, _) = HistoryArchiveFileStore::open(
            archive_path,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )
        .map_err(|_| ApiError::Unavailable)?;
        let previous_records = archive.read_records_for_object(
            request.device_instance,
            request.object_type,
            request.object_instance,
            None,
            1,
        );
        let archived_reference_time = previous_records.first().and_then(|(_, previous)| {
            bacnet_history_reference_time_from_record(&serde_json::json!({
                "timestamp": previous.timestamp.clone()
            }))
        });
        let reference_time = request
            .reference_time
            .or(archived_reference_time)
            .map(BacnetHistoryReferenceTime::to_json)
            .unwrap_or_else(|| {
                // Niagara BAbstractBacnetHistory initializes ReferenceTime to UTC epoch.
                serde_json::json!({
                    "year": 1970, "month": 1, "day": 1,
                    "hour": 0, "minute": 0, "second": 0, "hundredths": 0
                })
            });
        let initial_mode = request.range_mode.as_deref().unwrap_or("sequence");
        // Niagara persists lastSequenceNumberProcessed with the history. The
        // latest durable AVIC archive record is that cursor; first_sequence is
        // only the initial cursor when this TrendLog has no archived records.
        let resume_sequence = previous_records
            .first()
            .map(|(_, previous)| bacnet_history_next_sequence(previous.sequence))
            .unwrap_or(request.first_sequence);
        let read_history_metadata = |property_id: u32| {
            request_supervisor_bacnet_point_command(
                client.clone(),
                installation_id.clone(),
                project_id.clone(),
                station_id.clone(),
                driver_id.clone(),
                next_supervisor_request_id(),
                "read_bacnet_point",
                serde_json::json!({
                    "device_instance": request.device_instance,
                    "object_type": request.object_type,
                    "object_instance": request.object_instance,
                    "property_id": property_id,
                    "array_index": u32::MAX,
                    "timeout_ms": 10000
                }),
            )
        };
        // Niagara determineNextIndex() reads properties 145 and 141 only
        // for sequence mode; explicit/reference-time mode bypasses that path.
        let (mut total_record_count, mut record_count) = if initial_mode == "sequence" {
            (
                Some(bacnet_history_unsigned_property(
                    &read_history_metadata(145)?,
                    145,
                )?),
                Some(bacnet_history_unsigned_property(
                    &read_history_metadata(141)?,
                    141,
                )?),
            )
        } else {
            (None, None)
        };
        let mut active_mode = initial_mode.to_owned();
        let mut next_sequence = if active_mode == "sequence" {
            match bacnet_history_reconcile_next_sequence(
                resume_sequence,
                previous_records
                    .first()
                    .map(|(_, previous)| previous.sequence)
                    .or_else(|| request.first_sequence.checked_sub(1)),
                total_record_count.ok_or(ApiError::Unavailable)?,
                record_count.ok_or(ApiError::Unavailable)?,
            ) {
                Some(sequence) => sequence,
                None => {
                    return Ok::<_, ApiError>(serde_json::json!({
                        "project_id": project_id,
                        "station_id": station_id,
                        "driver_id": driver_id,
                        "device_instance": request.device_instance,
                        "object_type": request.object_type,
                        "object_instance": request.object_instance,
                        "first_sequence": request.first_sequence,
                        "history_import": {
                            "pages_read": 0,
                            "has_more_pages": false,
                            "duplicate_ack": false,
                            "active_range_mode": active_mode,
                            "next_first_sequence": resume_sequence,
                            "next_reference_time": reference_time,
                            "total_record_count": total_record_count,
                            "record_count": record_count,
                            "no_new_records": true
                        },
                        "archive": {
                            "appended_records": 0,
                            "total_records": archive.record_count(),
                            "durable": true
                        }
                    }));
                }
            }
        } else {
            resume_sequence
        };
        let mut reference_time = reference_time;
        let mut archive_records = Vec::new();
        let mut previous_page: Option<serde_json::Value> = None;
        let mut final_result: Option<serde_json::Value> = None;
        let mut generation: Option<u64> = None;
        let mut pages_read = 0usize;
        let has_more_pages;
        let mut duplicate_ack = false;
        let mut used_reference_time_fallback = false;
        const MAX_HISTORY_PAGES_PER_IMPORT: usize = 3;

        loop {
            if pages_read >= MAX_HISTORY_PAGES_PER_IMPORT {
                has_more_pages = true;
                break;
            }
            // TrendLogs may advance while a multi-page import is in progress.
            // Refresh the retention window before every continuation page.
            // If the next cursor has fallen out of the retained window, abort
            // the whole in-memory import; never persist a partial/gapped run.
            if pages_read > 0 && active_mode == "sequence" {
                let fresh_total =
                    bacnet_history_unsigned_property(&read_history_metadata(145)?, 145)?;
                let fresh_count =
                    bacnet_history_unsigned_property(&read_history_metadata(141)?, 141)?;
                match bacnet_history_check_continuation_window(
                    next_sequence,
                    fresh_total,
                    fresh_count,
                ) {
                    BacnetHistoryContinuation::Continue => {}
                    BacnetHistoryContinuation::CursorExpired => {
                        return Err(ApiError::Unavailable);
                    }
                    BacnetHistoryContinuation::Complete => {
                        total_record_count = Some(fresh_total);
                        record_count = Some(fresh_count);
                        has_more_pages = false;
                        break;
                    }
                }
                total_record_count = Some(fresh_total);
                record_count = Some(fresh_count);
            }
            let mut result = request_supervisor_bacnet_point_command(
                client.clone(),
                installation_id.clone(),
                project_id.clone(),
                station_id.clone(),
                driver_id.clone(),
                if pages_read == 0 {
                    request_id.clone()
                } else {
                    next_supervisor_request_id()
                },
                "read_bacnet_history",
                serde_json::json!({
                    "device_instance": request.device_instance,
                    "object_type": request.object_type,
                    "object_instance": request.object_instance,
                    "first_sequence": next_sequence,
                    "count": request.count,
                    "range_mode": active_mode,
                    "reference_time": reference_time.clone(),
                    "timeout_ms": 10000
                }),
            )?;
            if active_mode == "sequence"
                && bacnet_history_reject_requires_reference_time_fallback(&result)
            {
                active_mode = "time".to_owned();
                used_reference_time_fallback = true;
                result = request_supervisor_bacnet_point_command(
                    client.clone(),
                    installation_id.clone(),
                    project_id.clone(),
                    station_id.clone(),
                    driver_id.clone(),
                    next_supervisor_request_id(),
                    "read_bacnet_history",
                    serde_json::json!({
                        "device_instance": request.device_instance,
                        "object_type": request.object_type,
                        "object_instance": request.object_instance,
                        "first_sequence": next_sequence,
                        "count": request.count,
                        "range_mode": "time",
                        "reference_time": reference_time.clone(),
                        "timeout_ms": 10000
                    }),
                )?;
            }

            let page_generation = result
                .get("runtime_generation")
                .and_then(serde_json::Value::as_u64)
                .filter(|value| *value > 0)
                .ok_or(ApiError::Unavailable)?;
            if generation.is_some_and(|expected| expected != page_generation) {
                return Err(ApiError::Unavailable);
            }
            generation = Some(page_generation);

            let worker_payload = result
                .get("result")
                .and_then(serde_json::Value::as_object)
                .ok_or(ApiError::Unavailable)?;
            let page_value = serde_json::Value::Object(worker_payload.clone());
            if bacnet_history_ack_is_duplicate(previous_page.as_ref(), &page_value) {
                duplicate_ack = true;
                has_more_pages = true;
                break;
            }
            previous_page = Some(page_value);

            let worker_records = worker_payload
                .get("records")
                .and_then(serde_json::Value::as_array)
                .ok_or(ApiError::Unavailable)?;
            if worker_records.len() > usize::from(request.count) {
                return Err(ApiError::Unavailable);
            }
            let declared_item_count = worker_payload
                .get("item_count")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .ok_or(ApiError::Unavailable)?;
            if declared_item_count != worker_records.len() {
                return Err(ApiError::Unavailable);
            }
            if worker_payload
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(request.object_type))
                || worker_payload
                    .get("object_instance")
                    .and_then(serde_json::Value::as_u64)
                    != Some(u64::from(request.object_instance))
            {
                return Err(ApiError::Unavailable);
            }
            let declared_first_sequence = worker_payload
                .get("first_sequence")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0)
                .ok_or(ApiError::Unavailable)?;
            if active_mode == "sequence" && declared_first_sequence != next_sequence {
                return Err(ApiError::Unavailable);
            }
            let page_sequences = worker_records
                .iter()
                .map(|item| {
                    item.get("sequence")
                        .and_then(serde_json::Value::as_u64)
                        .and_then(|value| u32::try_from(value).ok())
                        .filter(|value| *value > 0)
                        .ok_or(ApiError::Unavailable)
                })
                .collect::<Result<Vec<_>, _>>()?;
            if !bacnet_history_sequences_are_contiguous(&page_sequences, declared_first_sequence) {
                return Err(ApiError::Unavailable);
            }
            let mut page_last_sequence = None;
            let mut page_last_record = None;
            for item in worker_records {
                let sequence = item
                    .get("sequence")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| *value > 0)
                    .ok_or(ApiError::Unavailable)?;
                let datum_tag = item
                    .get("datum_tag")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|value| u8::try_from(value).ok())
                    .filter(|value| *value <= 10)
                    .ok_or(ApiError::Unavailable)?;
                let status_flags = item
                    .get("status_flags")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or(ApiError::Unavailable)?;
                let timestamp = item
                    .get("timestamp")
                    .filter(|value| value.is_object())
                    .cloned()
                    .ok_or(ApiError::Unavailable)?;
                archive_records.push(HistoryArchiveRecord {
                    project_id: project_id.clone(),
                    application_id: application_id.clone(),
                    station_id: station_id.clone(),
                    driver_id: driver_id.clone(),
                    runtime_generation: page_generation,
                    device_instance: request.device_instance,
                    object_type: request.object_type,
                    object_instance: request.object_instance,
                    sequence,
                    datum_tag,
                    status_flags,
                    timestamp: timestamp.clone(),
                    value: item.get("value").cloned().ok_or(ApiError::Unavailable)?,
                });
                page_last_sequence = Some(sequence);
                page_last_record = Some(serde_json::json!({"timestamp": timestamp}));
            }
            pages_read += 1;
            final_result = Some(result.clone());

            let more_items = worker_payload
                .get("more_items")
                .and_then(serde_json::Value::as_bool)
                .ok_or(ApiError::Unavailable)?;
            let includes_last_item = worker_payload
                .get("includes_last_item")
                .and_then(serde_json::Value::as_bool)
                .ok_or(ApiError::Unavailable)?;
            let needs_more = bacnet_history_page_requires_next(
                worker_records.len(),
                more_items,
                includes_last_item,
            );
            // The returned cursor always points after the last durably
            // accepted record, even when this page is currently complete.
            // A later import may observe new TrendLog records after downtime.
            if let Some(last_sequence) = page_last_sequence {
                next_sequence = bacnet_history_next_sequence(last_sequence);
            } else if needs_more {
                has_more_pages = true;
                break;
            }
            if let Some(next_time) = page_last_record
                .as_ref()
                .and_then(bacnet_history_reference_time_from_record)
            {
                reference_time = next_time.to_json();
            } else if active_mode == "time" && needs_more {
                has_more_pages = true;
                break;
            }
            if !needs_more {
                has_more_pages = false;
                break;
            }
            if pages_read >= MAX_HISTORY_PAGES_PER_IMPORT {
                has_more_pages = true;
                break;
            }
        }

        let generation = generation.ok_or(ApiError::Unavailable)?;
        let result = final_result.ok_or(ApiError::Unavailable)?;
        let appended = archive
            .append_page(&archive_records)
            .map_err(|_| ApiError::Unavailable)?;
        let archive_count = archive.record_count();
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_type": request.object_type,
            "object_instance": request.object_instance,
            "first_sequence": request.first_sequence,
            "history_import": {
                "pages_read": pages_read,
                "has_more_pages": has_more_pages,
                "duplicate_ack": duplicate_ack,
                "active_range_mode": active_mode,
                "next_first_sequence": next_sequence,
                "next_reference_time": reference_time,
                "total_record_count": total_record_count,
                "record_count": record_count
            },
            "used_reference_time_fallback": used_reference_time_fallback,
            "archive": {
                "appended_records": appended,
                "total_records": archive_count,
                "durable": true,
                "runtime_generation": generation
            },
            "worker": result
        }))
    });
    // Three bounded ReadRange pages plus one possible RejectException fallback.
    match time::timeout(Duration::from_secs(50), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn read_bacnet_history_records(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Query(request): Query<BacnetHistoryRecordsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_READ_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_303
        || !matches!(request.object_type, 20 | 25 | 27)
        || request.object_instance > 4_194_302
        || request.before_order == Some(0)
    {
        return Err(ApiError::BadRequest("Invalid BACnet History query"));
    }
    let limit = request.limit.unwrap_or(200);
    if !(1..=2_000).contains(&limit) {
        return Err(ApiError::BadRequest("History page limit must be 1..2000"));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let store = command.store.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &command.registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "History query is available only for BACnet/IP drivers",
            ));
        }
        let archive_path = store.root_dir().join("station-history").join(format!(
            "{}-{}-{}-{}.jsonl",
            history_archive_component(&project_id),
            history_archive_component(&application_id),
            history_archive_component(&station_id),
            history_archive_component(&driver_id)
        ));
        let (archive, _) = HistoryArchiveFileStore::open(
            archive_path,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )
        .map_err(|_| ApiError::Unavailable)?;
        let cursor = request.before_order;
        let records = archive.read_records_for_object(
            request.device_instance,
            request.object_type,
            request.object_instance,
            cursor,
            limit,
        );
        let next_cursor = if records.len() == limit {
            records
                .last()
                .map(|(order, _)| serde_json::json!({ "before_order": order }))
        } else {
            None
        };
        let records = records
            .into_iter()
            .map(|(_, record)| record)
            .collect::<Vec<_>>();
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "application_id": application_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_type": request.object_type,
            "object_instance": request.object_instance,
            "records": records,
            "next_cursor": next_cursor,
            "durable_archive": true,
            "archive_platform": "host_verified"
        }))
    });
    match time::timeout(Duration::from_secs(10), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

async fn check_bacnet_priority_array(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetPointDiscoverCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    validate_id(&driver_id)?;
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.device_instance > 4_194_303
        || request.object_type >= 64
        || request.object_instance > 4_194_303
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet point object identifier",
        ));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&supervisor_entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client;
    let installation_id = supervisor_entry.installation_id;
    let request_id = next_supervisor_request_id();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Priority Array check is available only for BACnet/IP drivers",
            ));
        }
        let result = request_supervisor_bacnet_point_command(
            client,
            installation_id,
            project_id.clone(),
            station_id.clone(),
            driver_id.clone(),
            request_id,
            "check_bacnet_priority_array",
            serde_json::json!({
                "device_instance": request.device_instance,
                "object_type": request.object_type,
                "object_instance": request.object_instance,
                "timeout_ms": 10000
            }),
        )?;
        Ok::<_, ApiError>(serde_json::json!({
            "project_id": project_id,
            "station_id": station_id,
            "driver_id": driver_id,
            "device_instance": request.device_instance,
            "object_type": request.object_type,
            "object_instance": request.object_instance,
            "worker": result
        }))
    });
    match time::timeout(Duration::from_secs(20), task).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

/// Validate the typed BACnet Present_Value command envelope before it crosses
/// the authenticated Host Control boundary. BACnet Enumerated is a general
/// application tag, but Multi-State Present_Value is constrained by the
/// object's Number_Of_States and is one-based; zero is not a valid state.
fn valid_bacnet_point_write_value(object_type: u32, envelope: &serde_json::Value) -> bool {
    let Some(fields) = envelope.as_object() else {
        return false;
    };
    if fields.len() != 2 {
        return false;
    }
    let kind = envelope.get("kind").and_then(serde_json::Value::as_str);
    let Some(value) = envelope.get("value") else {
        return false;
    };
    let relinquish = kind == Some("null") && value.is_null();
    match object_type {
        1 | 2 => {
            relinquish
                || (kind == Some("real")
                    && value
                        .as_f64()
                        .is_some_and(|number| number.is_finite() && (number as f32).is_finite()))
        }
        4 | 5 => relinquish || (kind == Some("boolean") && value.is_boolean()),
        14 | 19 => {
            relinquish
                || (kind == Some("enumerated") && value.as_u64().is_some_and(|number| number > 0))
        }
        _ => false,
    }
}

async fn write_bacnet_point(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetPointWriteCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [&project_id, &application_id, &station_id, &driver_id] {
        validate_id(id)?;
    }
    validate_id(&request.point_id)?;
    if request.device_instance > 4_194_302
        || request.object_instance > 4_194_302
        || !matches!(request.object_type, 1 | 2 | 4 | 5 | 14 | 19)
        || !(1..=16).contains(&request.priority)
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet command target or priority",
        ));
    }
    if !valid_bacnet_point_write_value(request.object_type, &request.value) {
        return Err(ApiError::BadRequest(
            "BACnet write value does not match the remote object type",
        ));
    }

    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let supervisor_entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_write_point_at(&supervisor_entry.installation_id, &project_id, &station_id) {
        return Err(ApiError::Forbidden);
    }
    let client = supervisor_entry.client.clone();
    let installation_id = supervisor_entry.installation_id.clone();
    let request_id = next_supervisor_request_id();
    let session_token = principal
        .session_token
        .clone()
        .ok_or(ApiError::Unauthorized)?;
    let store = command.store.clone();
    let registry = command.registry.clone();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "WriteProperty is available only for BACnet/IP drivers",
            ));
        }
        request_supervisor_bacnet_point_command(
            client,
            installation_id,
            project_id,
            station_id,
            driver_id,
            request_id,
            "write_bacnet_point",
            serde_json::json!({
                "session_token": session_token,
                "point_id": request.point_id,
                "device_instance": request.device_instance,
                "object_type": request.object_type,
                "object_instance": request.object_instance,
                "property_id": 85,
                "array_index": u32::MAX,
                "priority": request.priority,
                "value": request.value,
                "timeout_ms": 10000
            }),
        )
    });
    match time::timeout(Duration::from_secs(25), task).await {
        Ok(Ok(Ok(result))) => {
            let payload = result.get("result").ok_or(ApiError::Unavailable)?;
            if payload
                .get("acknowledged")
                .and_then(serde_json::Value::as_bool)
                != Some(true)
                || payload.get("readback").is_none()
                || payload
                    .get("telemetry_delivery")
                    .and_then(serde_json::Value::as_str)
                    != Some("ingress_admitted")
            {
                return Err(ApiError::Unavailable);
            }
            Ok(Json(result))
        }
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::Internal),
        Err(_) => Err(ApiError::Unavailable),
    }
}

fn bacnet_lease_session(
    principal: &EngineeringPrincipal,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
) -> Result<String, ApiError> {
    if !principal.can_write_point_at(installation_id, project_id, station_id) {
        return Err(ApiError::Forbidden);
    }
    principal
        .session_token
        .clone()
        .ok_or(ApiError::Unauthorized)
}

struct SupervisorBacnetLeaseScope {
    installation_id: String,
    project_id: String,
    station_id: String,
    driver_instance_id: Option<String>,
}

fn request_supervisor_bacnet_lease_operation(
    client: Arc<dyn HostControlRequestClient>,
    scope: SupervisorBacnetLeaseScope,
    request_id: String,
    operation: &'static str,
    mut command_payload: serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    let SupervisorBacnetLeaseScope {
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
    } = scope;
    let payload = command_payload.as_object_mut().ok_or(ApiError::Internal)?;
    payload.insert("installation_id".into(), installation_id.into());
    payload.insert("project_id".into(), project_id.into());
    payload.insert("station_id".into(), station_id.into());
    if let Some(driver_id) = driver_instance_id {
        payload.insert("driver_instance_id".into(), driver_id.into());
    }
    let body = serde_json::to_vec(&serde_json::json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": HOST_CONTROL_MUTATION_VERSION,
        "request_id": request_id,
        "operation": operation,
        "payload": command_payload
    }))
    .map_err(|_| ApiError::Internal)?;
    let response = client
        .request(body, Duration::from_secs(17))
        .map_err(|_| ApiError::Unavailable)?;
    let response: serde_json::Value =
        serde_json::from_slice(&response).map_err(|_| ApiError::Unavailable)?;
    if response.get("contract").and_then(serde_json::Value::as_str) != Some(HOST_CONTROL_CONTRACT)
        || response.get("version").and_then(serde_json::Value::as_u64)
            != Some(HOST_CONTROL_MUTATION_VERSION)
        || response
            .get("request_id")
            .and_then(serde_json::Value::as_str)
            != Some(request_id.as_str())
        || response.get("ok").and_then(serde_json::Value::as_bool) != Some(true)
    {
        return Err(ApiError::Unavailable);
    }
    response.get("result").cloned().ok_or(ApiError::Unavailable)
}

async fn grant_bacnet_command_lease(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetCommandLeaseGrant>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [&project_id, &application_id, &station_id, &driver_id] {
        validate_id(id)?;
    }
    if request.point_ids.is_empty()
        || request.point_ids.len() > 128
        || request.point_ids.iter().any(|id| validate_id(id).is_err())
        || request.allowed_priorities.is_empty()
        || request.allowed_priorities.len() > 16
        || request
            .allowed_priorities
            .iter()
            .any(|p| !(1..=16).contains(p))
        || request
            .allowed_priorities
            .iter()
            .collect::<BTreeSet<_>>()
            .len()
            != request.allowed_priorities.len()
        || !(1_000..=300_000).contains(&request.duration_ms)
    {
        return Err(ApiError::BadRequest(
            "Invalid BACnet command lease scope or duration",
        ));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    // bacnet_lease_session performs the authoritative installation/project/station RBAC check.
    // Do not consult the legacy installation_ids cache: persisted scoped principals intentionally leave it empty.
    let session_token =
        bacnet_lease_session(&principal, &entry.installation_id, &project_id, &station_id)?;
    let client = entry.client.clone();
    let installation_id = entry.installation_id.clone();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let request_id = next_supervisor_request_id();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Command leases are available only for BACnet drivers",
            ));
        }
        request_supervisor_bacnet_lease_operation(
            client,
            SupervisorBacnetLeaseScope {
                installation_id,
                project_id,
                station_id,
                driver_instance_id: Some(driver_id),
            },
            request_id,
            "grant_bacnet_command_lease",
            serde_json::json!({"session_token":session_token,"point_ids":request.point_ids,
                "allowed_priorities":request.allowed_priorities,"duration_ms":request.duration_ms}),
        )
    });
    match time::timeout(Duration::from_secs(20), task).await {
        Ok(Ok(Ok(value))) => Ok(Json(value)),
        Ok(Ok(Err(error))) => Err(error),
        _ => Err(ApiError::Unavailable),
    }
}

async fn renew_bacnet_command_lease(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetCommandLeaseRenew>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [
        &project_id,
        &application_id,
        &station_id,
        &driver_id,
        &request.lease_id,
        &request.point_id,
    ] {
        validate_id(id)?;
    }
    if !(1_000..=300_000).contains(&request.duration_ms) {
        return Err(ApiError::BadRequest("Invalid BACnet lease duration"));
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    // bacnet_lease_session performs the authoritative installation/project/station RBAC check.
    // Do not consult the legacy installation_ids cache: persisted scoped principals intentionally leave it empty.
    let session_token =
        bacnet_lease_session(&principal, &entry.installation_id, &project_id, &station_id)?;
    let client = entry.client.clone();
    let installation_id = entry.installation_id.clone();
    let store = command.store.clone();
    let registry = command.registry.clone();
    let request_id = next_supervisor_request_id();
    let task = task::spawn_blocking(move || {
        let batch = current_discovery_batch(
            &store,
            &registry,
            &project_id,
            &application_id,
            &station_id,
            &driver_id,
        )?;
        if batch.protocol != "bacnet" {
            return Err(ApiError::BadRequest(
                "Command leases are available only for BACnet drivers",
            ));
        }
        request_supervisor_bacnet_lease_operation(
            client,
            SupervisorBacnetLeaseScope {
                installation_id,
                project_id,
                station_id,
                driver_instance_id: Some(driver_id),
            },
            request_id,
            "renew_bacnet_command_lease",
            serde_json::json!({"session_token":session_token,"lease_id":request.lease_id,
                "point_id":request.point_id,"duration_ms":request.duration_ms}),
        )
    });
    match time::timeout(Duration::from_secs(20), task).await {
        Ok(Ok(Ok(value))) => Ok(Json(value)),
        Ok(Ok(Err(error))) => Err(error),
        _ => Err(ApiError::Unavailable),
    }
}

async fn revoke_bacnet_command_lease(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, application_id, station_id, driver_id)): Path<(
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<BacnetCommandLeaseRevoke>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [
        &project_id,
        &application_id,
        &station_id,
        &driver_id,
        &request.lease_id,
        &request.point_id,
    ] {
        validate_id(id)?;
    }
    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    // bacnet_lease_session performs the authoritative installation/project/station RBAC check.
    // Do not consult the legacy installation_ids cache: persisted scoped principals intentionally leave it empty.
    let session_token =
        bacnet_lease_session(&principal, &entry.installation_id, &project_id, &station_id)?;
    let client = entry.client.clone();
    let installation_id = entry.installation_id.clone();
    let request_id = next_supervisor_request_id();
    let value = task::spawn_blocking(move || {
        request_supervisor_bacnet_lease_operation(
            client,
            SupervisorBacnetLeaseScope {
                installation_id,
                project_id,
                station_id,
                driver_instance_id: None,
            },
            request_id,
            "revoke_bacnet_command_lease",
            serde_json::json!({"session_token":session_token,"lease_id":request.lease_id,"point_id":request.point_id}),
        )
    });
    match time::timeout(Duration::from_secs(20), value).await {
        Ok(Ok(Ok(result))) => Ok(Json(result)),
        Ok(Ok(Err(error))) => Err(error),
        _ => Err(ApiError::Unavailable),
    }
}

async fn accept_discovered_device(
    Extension(principal): Extension<EngineeringPrincipal>,
    Extension(command): Extension<Arc<DiscoveryCommandContext>>,
    Path((project_id, application_id, station_id, network_id, driver_id, observation_id)): Path<(
        String,
        String,
        String,
        String,
        String,
        String,
    )>,
    Json(request): Json<AcceptDiscoveredDeviceCommand>,
) -> Result<Json<serde_json::Value>, ApiError> {
    for id in [
        &project_id,
        &application_id,
        &station_id,
        &network_id,
        &driver_id,
        &observation_id,
        &request.device_id,
    ] {
        validate_id(id)?;
    }
    if !principal.scopes.contains(DRIVER_CONFIGURE_SCOPE) {
        return Err(ApiError::Forbidden);
    }
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if request.transaction_id.trim().is_empty()
        || request.transaction_id.len() > 128
        || request
            .transaction_id
            .bytes()
            .any(|byte| byte.is_ascii_control())
        || request.device_name.trim().is_empty()
        || request.device_name.len() > 256
        || request.expected_generation.trim().is_empty()
    {
        return Err(ApiError::BadRequest(
            "Invalid discovered device acceptance command",
        ));
    }
    let accepted_device_id = request.device_id.clone();
    let acceptance = DiscoveredDeviceAcceptance {
        project_id: project_id.clone(),
        application_id,
        station_id,
        network_id,
        driver_id,
        observation_id,
        device_id: request.device_id,
        device_name: request.device_name,
        expected_generation: request.expected_generation,
        expected_application_revision: request.expected_application_revision,
        expected_document_revision: request.expected_document_revision,
        expected_station_revision: request.expected_station_revision,
    };
    let store = command.store.clone();
    let registry = command.registry.clone();
    let actor = principal.subject;
    let transaction_id = request.transaction_id;
    let task = task::spawn_blocking(move || {
        store
            .accept_discovered_device(&transaction_id, &acceptance, &actor, &registry)
            .map_err(|_| ApiError::Conflict)
    });
    match time::timeout(Duration::from_secs(10), task).await {
        Ok(Ok(Ok(manifest))) => Ok(Json(serde_json::json!({
            "accepted": true,
            "device_id": accepted_device_id,
            "generation": manifest.transaction_id,
            "identity_verified": false
        }))),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_join_error)) => Err(ApiError::Internal),
        Err(_elapsed) => Err(ApiError::Unavailable),
    }
}

async fn require_authenticated_principal(request: Request<Body>, next: Next) -> Response {
    match request.extensions().get::<EngineeringPrincipal>() {
        Some(principal) if !principal.subject.trim().is_empty() => secured(next.run(request).await),
        _ => secured(ApiError::Unauthorized.into_response()),
    }
}

fn require_tree_scope(principal: &EngineeringPrincipal) -> Result<(), ApiError> {
    if principal.scopes.contains(TREE_READ_SCOPE) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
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
        EngineeringTreeReadError::Transactional(_) => ApiError::Internal,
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

fn require_project_or_station_access(
    principal: &EngineeringPrincipal,
    project_id: &str,
    station_id: &str,
) -> Result<(), ApiError> {
    if principal.can_read_station(project_id, station_id) {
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
    require_tree_scope(&principal)?;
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
    require_tree_scope(&principal)?;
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
    require_tree_scope(&principal)?;
    validate_id(&query.node_id)?;
    run_read(state.clone(), move || {
        state.tree.breadcrumbs(&project_id, &query.node_id)
    })
    .await
    .map(Json)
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
    require_project_or_station_access(&principal, &project_id, &station_id)?;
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

async fn supervisor_workers(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, application_id, station_id)): Path<(String, String, String)>,
) -> Result<Json<SupervisorWorkerSnapshotDto>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    require_project_or_station_access(&principal, &project_id, &station_id)?;
    if !principal.scopes.contains(DRIVER_READ_SCOPE) {
        return Err(ApiError::Forbidden);
    }

    let tree = state.tree.clone();
    let catalog = run_read(state.clone(), {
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

    let key = SupervisorStationKey {
        project_id: project_id.clone(),
        application_id: application_id.clone(),
        station_id: station_id.clone(),
    };
    let entry = state
        .supervisors
        .get(&key)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::Unavailable)?;
    if !principal.can_read_installation(&entry.installation_id) {
        return Err(ApiError::Forbidden);
    }
    let installation_id = entry.installation_id;
    let client = entry.client;
    let request_id = next_supervisor_request_id();
    let request_project_id = project_id.clone();
    let request_station_id = station_id.clone();
    let task = task::spawn_blocking(move || {
        request_supervisor_station_inventory(
            client,
            &installation_id,
            &request_project_id,
            &request_station_id,
            &request_id,
        )
    });
    let workers = match time::timeout(READ_TIMEOUT, task).await {
        Ok(Ok(result)) => result?,
        Ok(Err(_join_error)) => return Err(ApiError::Internal),
        Err(_elapsed) => return Err(ApiError::Unavailable),
    };

    let runtime_state = if workers.is_empty() {
        "empty"
    } else if workers.iter().all(|worker| {
        worker
            .get("supervisor")
            .and_then(|value| value.get("availability"))
            .and_then(serde_json::Value::as_str)
            == Some("available")
            && worker
                .get("supervisor")
                .and_then(|value| value.get("generation_matches_artifact"))
                .and_then(serde_json::Value::as_bool)
                == Some(true)
    }) {
        "available"
    } else {
        "degraded"
    };

    Ok(Json(SupervisorWorkerSnapshotDto {
        project_id,
        application_id,
        station_id,
        application_revision: catalog.application_revision,
        station_revision: catalog.station_revision,
        runtime_state,
        workers,
    }))
}

fn next_supervisor_request_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    format!(
        "engineering-api-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

fn current_discovery_batch(
    store: &TransactionalEngineeringStore,
    registry: &BlockTypeRegistry,
    project_id: &str,
    application_id: &str,
    station_id: &str,
    driver_instance_id: &str,
) -> Result<DiscoveryInboxBatch, ApiError> {
    let (generation, snapshot, _actor) = store
        .load_current(registry)
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::NotFound)?;
    if snapshot.project.id != project_id {
        return Err(ApiError::NotFound);
    }
    let application = snapshot
        .project
        .applications
        .iter()
        .find(|application| application.id == application_id)
        .ok_or(ApiError::NotFound)?;
    let document = snapshot
        .stations
        .iter()
        .find(|document| {
            document.project_id == project_id && document.application_id == application_id
        })
        .ok_or(ApiError::NotFound)?;
    if document.application_revision != application.revision {
        return Err(ApiError::Conflict);
    }
    let station = document
        .stations
        .iter()
        .find(|station| station.id == station_id)
        .ok_or(ApiError::NotFound)?;
    let driver = station
        .networks
        .iter()
        .flat_map(|network| network.drivers.iter())
        .find(|driver| driver.id == driver_instance_id)
        .ok_or(ApiError::NotFound)?;
    let manifest = document
        .driver_catalog
        .iter()
        .find(|manifest| {
            manifest.id == driver.manifest_id && manifest.version == driver.manifest_version
        })
        .ok_or(ApiError::Conflict)?;
    Ok(DiscoveryInboxBatch {
        project_id: project_id.to_owned(),
        application_id: application_id.to_owned(),
        station_id: station_id.to_owned(),
        driver_id: driver_instance_id.to_owned(),
        protocol: manifest.protocol.0.clone(),
        expected_generation: generation,
        expected_application_revision: application.revision,
        expected_document_revision: document.revision,
        expected_station_revision: station.revision,
        observations: Vec::new(),
    })
}

struct SupervisorDiscoveryRequest {
    client: Arc<dyn HostControlRequestClient>,
    installation_id: String,
    project_id: String,
    station_id: String,
    driver_instance_id: String,
    probe: serde_json::Value,
    request_id: String,
    expected_protocol: String,
}

// The supervisor command envelope deliberately carries the complete scoped identity,
// request correlation and operation payload in one boundary helper.
#[allow(clippy::too_many_arguments)]
fn bacnet_history_reference_time_from_record(
    record: &serde_json::Value,
) -> Option<BacnetHistoryReferenceTime> {
    let timestamp = record.get("timestamp")?;
    let value = BacnetHistoryReferenceTime {
        year: u16::try_from(timestamp.get("year")?.as_u64()?).ok()?,
        month: u8::try_from(timestamp.get("month")?.as_u64()?).ok()?,
        day: u8::try_from(timestamp.get("day")?.as_u64()?).ok()?,
        hour: u8::try_from(timestamp.get("hour")?.as_u64()?).ok()?,
        minute: u8::try_from(timestamp.get("minute")?.as_u64()?).ok()?,
        second: u8::try_from(timestamp.get("second")?.as_u64()?).ok()?,
        hundredths: u8::try_from(timestamp.get("hundredths")?.as_u64()?).ok()?,
    };
    value.is_valid().then_some(value)
}

fn bacnet_history_ack_is_duplicate(
    previous: Option<&serde_json::Value>,
    current: &serde_json::Value,
) -> bool {
    previous == Some(current)
}

fn bacnet_history_page_requires_next(
    record_count: usize,
    more_items: bool,
    includes_last_item: bool,
) -> bool {
    record_count > 0 && (more_items || !includes_last_item)
}

fn bacnet_history_next_sequence(last_sequence: u32) -> u32 {
    if last_sequence == u32::MAX {
        1
    } else {
        last_sequence + 1
    }
}

fn bacnet_history_sequences_are_contiguous(sequences: &[u32], first: u32) -> bool {
    if first == 0 {
        return false;
    }
    let mut expected = first;
    for sequence in sequences {
        if *sequence == 0 || *sequence != expected {
            return false;
        }
        expected = bacnet_history_next_sequence(*sequence);
    }
    true
}

/// Mirrors Niagara BAbstractBacnetHistory.determineNextIndex() after the
/// caller has advanced the last durably archived sequence.
/// BACnet sequence numbers use 1..=u32::MAX; zero is never a valid sequence.
fn bacnet_history_reconcile_next_sequence(
    expected_sequence: u32,
    last_sequence_processed: Option<u32>,
    total_record_count: u32,
    record_count: u32,
) -> Option<u32> {
    if record_count == 0 || last_sequence_processed == Some(total_record_count) {
        return None;
    }

    let mut next = expected_sequence;
    if record_count <= total_record_count {
        let oldest = total_record_count - record_count + 1;
        if next < oldest || next > total_record_count {
            next = oldest;
        }
    } else {
        // Niagara uses MAX_SEQ_NUM - Record_Count - Total_Record_Count + 1
        // for the circular window spanning the sequence-number rollover.
        let oldest =
            i64::from(u32::MAX) - i64::from(record_count) - i64::from(total_record_count) + 1;
        if i64::from(next) < oldest && next > total_record_count {
            if !(1..=i64::from(u32::MAX)).contains(&oldest) {
                return None;
            }
            next = oldest as u32;
        }
    }
    Some(next)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BacnetHistoryContinuation {
    Continue,
    Complete,
    CursorExpired,
}

fn bacnet_history_check_continuation_window(
    next_sequence: u32,
    total_record_count: u32,
    record_count: u32,
) -> BacnetHistoryContinuation {
    let last_sequence = if next_sequence == 1 {
        u32::MAX
    } else {
        next_sequence - 1
    };
    match bacnet_history_reconcile_next_sequence(
        next_sequence,
        Some(last_sequence),
        total_record_count,
        record_count,
    ) {
        Some(reconciled) if reconciled == next_sequence => BacnetHistoryContinuation::Continue,
        Some(_) => BacnetHistoryContinuation::CursorExpired,
        None => BacnetHistoryContinuation::Complete,
    }
}

fn bacnet_history_unsigned_property(
    response: &serde_json::Value,
    property_id: u32,
) -> Result<u32, ApiError> {
    let worker_result = response
        .get("result")
        .and_then(serde_json::Value::as_object)
        .ok_or(ApiError::Unavailable)?;
    if worker_result
        .get("property_id")
        .and_then(serde_json::Value::as_u64)
        != Some(u64::from(property_id))
        || worker_result
            .get("array_index")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(u32::MAX))
    {
        return Err(ApiError::Unavailable);
    }
    let typed = worker_result
        .get("typed_value")
        .and_then(serde_json::Value::as_object)
        .ok_or(ApiError::Unavailable)?;
    if typed.get("value_type").and_then(serde_json::Value::as_str) != Some("unsigned") {
        return Err(ApiError::Unavailable);
    }
    typed
        .get("value")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or(ApiError::Unavailable)
}

fn bacnet_history_reject_requires_reference_time_fallback(result: &serde_json::Value) -> bool {
    result
        .get("result")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|error| {
            error.get("code").and_then(serde_json::Value::as_str) == Some("BACNET_REJECT")
                && error
                    .get("reject_reason")
                    .and_then(serde_json::Value::as_u64)
                    == Some(6)
        })
}

#[allow(clippy::too_many_arguments)] // Mirrors the authenticated supervisor command envelope.
fn request_supervisor_bacnet_point_command(
    client: Arc<dyn HostControlRequestClient>,
    installation_id: String,
    project_id: String,
    station_id: String,
    driver_instance_id: String,
    request_id: String,
    operation: &'static str,
    command_payload: serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    request_supervisor_bacnet_point_command_with_timeout(
        client,
        installation_id,
        project_id,
        station_id,
        driver_instance_id,
        request_id,
        operation,
        command_payload,
        Duration::from_secs(17),
    )
}

#[allow(clippy::too_many_arguments)]
fn request_supervisor_bacnet_point_command_with_timeout(
    client: Arc<dyn HostControlRequestClient>,
    installation_id: String,
    project_id: String,
    station_id: String,
    driver_instance_id: String,
    request_id: String,
    operation: &'static str,
    command_payload: serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value, ApiError> {
    let mut payload = command_payload
        .as_object()
        .cloned()
        .ok_or(ApiError::Internal)?;
    payload.insert(
        "installation_id".to_owned(),
        serde_json::Value::String(installation_id),
    );
    payload.insert(
        "project_id".to_owned(),
        serde_json::Value::String(project_id),
    );
    payload.insert(
        "station_id".to_owned(),
        serde_json::Value::String(station_id),
    );
    payload.insert(
        "driver_instance_id".to_owned(),
        serde_json::Value::String(driver_instance_id),
    );
    let body = serde_json::to_vec(&serde_json::json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": HOST_CONTROL_MUTATION_VERSION,
        "request_id": request_id.clone(),
        "operation": operation,
        "payload": payload
    }))
    .map_err(|_| ApiError::Internal)?;
    let response = client
        .request(body, timeout)
        .map_err(|_| ApiError::Unavailable)?;
    let response: serde_json::Value =
        serde_json::from_slice(&response).map_err(|_| ApiError::Unavailable)?;
    if response.get("contract").and_then(serde_json::Value::as_str) != Some(HOST_CONTROL_CONTRACT)
        || response.get("version").and_then(serde_json::Value::as_u64)
            != Some(HOST_CONTROL_MUTATION_VERSION)
        || response
            .get("request_id")
            .and_then(serde_json::Value::as_str)
            != Some(request_id.as_str())
    {
        return Err(ApiError::Unavailable);
    }
    if response.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        if response
            .get("error")
            .and_then(serde_json::Value::as_object)
            .and_then(|error| error.get("code"))
            .and_then(serde_json::Value::as_str)
            == Some("response_too_large")
        {
            return Err(ApiError::LearnPageTooLarge);
        }
        return Err(ApiError::Unavailable);
    }
    let result = response
        .get("result")
        .and_then(serde_json::Value::as_object)
        .ok_or(ApiError::Unavailable)?;
    let worker_id = result
        .get("worker_id")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 64)
        .ok_or(ApiError::Unavailable)?;
    let runtime_generation = result
        .get("runtime_generation")
        .and_then(serde_json::Value::as_u64)
        .filter(|value| *value > 0)
        .ok_or(ApiError::Unavailable)?;
    let worker_result = result
        .get("result")
        .filter(|value| value.is_object())
        .cloned()
        .ok_or(ApiError::Unavailable)?;
    Ok(serde_json::json!({
        "worker_id": worker_id,
        "runtime_generation": runtime_generation,
        "result": worker_result
    }))
}

fn request_supervisor_station_point_snapshot(
    client: Arc<dyn HostControlRequestClient>,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    point_ids: Vec<String>,
) -> Result<(u64, &'static str, Vec<RuntimePointDto>), ApiError> {
    // Keep the entire multi-page read inside the API's bounded read window.
    // Per-page timeouts alone allowed a large tree to outlive the caller timeout.
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    let mut combined: Option<(u64, &'static str, Vec<RuntimePointDto>)> = None;
    for page in point_ids.chunks(128) {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(ApiError::Unavailable);
        }
        let request_timeout = remaining.min(Duration::from_secs(3));
        let request_id = next_supervisor_request_id();
        let body = serde_json::to_vec(&serde_json::json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": request_id,
            "operation": "station_point_snapshot_page",
            "payload": {
                "station_id": station_id,
                "point_ids": page,
            }
        }))
        .map_err(|_| ApiError::Internal)?;
        let response = client
            .request(body, request_timeout)
            .map_err(|_| ApiError::Unavailable)?;
        let response: serde_json::Value =
            serde_json::from_slice(&response).map_err(|_| ApiError::Unavailable)?;
        if response.get("contract").and_then(serde_json::Value::as_str)
            != Some(HOST_CONTROL_CONTRACT)
            || response.get("version").and_then(serde_json::Value::as_u64)
                != Some(HOST_CONTROL_MUTATION_VERSION)
            || response
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                != Some(request_id.as_str())
            || response.get("ok").and_then(serde_json::Value::as_bool) != Some(true)
        {
            return Err(ApiError::Unavailable);
        }
        let result = response
            .get("result")
            .and_then(serde_json::Value::as_object)
            .ok_or(ApiError::Unavailable)?;
        if result.get("station_id").and_then(serde_json::Value::as_str) != Some(station_id) {
            return Err(ApiError::Unavailable);
        }
        if let Some(identity) = result
            .get("deployment_identity")
            .filter(|value| !value.is_null())
        {
            if identity
                .get("installation_id")
                .and_then(serde_json::Value::as_str)
                != Some(installation_id)
                || identity
                    .get("project_id")
                    .and_then(serde_json::Value::as_str)
                    != Some(project_id)
                || identity
                    .get("station_id")
                    .and_then(serde_json::Value::as_str)
                    != Some(station_id)
                || identity
                    .get("generation")
                    .and_then(serde_json::Value::as_u64)
                    != result.get("generation").and_then(serde_json::Value::as_u64)
            {
                return Err(ApiError::Unavailable);
            }
        }
        let generation = result
            .get("generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or(ApiError::Unavailable)?;
        let runtime_state = match result
            .get("runtime_state")
            .and_then(serde_json::Value::as_str)
        {
            Some("prepared") => "prepared",
            Some("running") => "running",
            Some("stopped") => "stopped",
            Some("faulted") => "faulted",
            _ => return Err(ApiError::Unavailable),
        };
        let values = result
            .get("points")
            .and_then(serde_json::Value::as_array)
            .filter(|values| values.len() == page.len())
            .ok_or(ApiError::Unavailable)?;
        let mut expected: BTreeSet<&str> = page.iter().map(String::as_str).collect();
        let mut points = Vec::with_capacity(values.len());
        for entry in values {
            let point_id = entry
                .get("point_id")
                .and_then(serde_json::Value::as_str)
                .filter(|value| expected.remove(*value))
                .ok_or(ApiError::Unavailable)?
                .to_owned();
            let value = match entry.get("value") {
                None | Some(serde_json::Value::Null) => None,
                Some(value) => {
                    let quality = match value.get("quality").and_then(serde_json::Value::as_str) {
                        Some("Good") | Some("good") => "good",
                        Some("Uncertain") | Some("uncertain") => "uncertain",
                        Some("Bad") | Some("bad") => "bad",
                        Some("CommLost") | Some("comm_lost") => "comm_lost",
                        _ => return Err(ApiError::Unavailable),
                    };
                    let read_u64 = |key: &str| {
                        value
                            .get(key)
                            .and_then(serde_json::Value::as_u64)
                            .ok_or(ApiError::Unavailable)
                    };
                    let source_id = value
                        .get("source_id")
                        .and_then(serde_json::Value::as_str)
                        .ok_or(ApiError::Unavailable)?;
                    let point_generation = read_u64("generation")?;
                    if point_generation != generation {
                        return Err(ApiError::Unavailable);
                    }
                    Some(RuntimePointValueDto {
                        value: value.get("value").cloned().ok_or(ApiError::Unavailable)?,
                        quality,
                        source_timestamp_ns: match value.get("source_timestamp_ns") {
                            None | Some(serde_json::Value::Null) => None,
                            Some(timestamp) => {
                                Some(timestamp.as_u64().ok_or(ApiError::Unavailable)?)
                            }
                        },
                        receive_timestamp_ns: read_u64("receive_timestamp_ns")?,
                        server_timestamp_ns: read_u64("server_timestamp_ns")?,
                        source_id: source_id.to_owned(),
                        generation: point_generation,
                        sequence: read_u64("sequence")?,
                        status_flags: u32::try_from(read_u64("status_flags")?)
                            .map_err(|_| ApiError::Unavailable)?,
                        schema_version: u16::try_from(read_u64("schema_version")?)
                            .map_err(|_| ApiError::Unavailable)?,
                    })
                }
            };
            let last_write_value = entry
                .get("last_write_value")
                .cloned()
                .filter(|value| !value.is_null());
            points.push(RuntimePointDto {
                point_id,
                value,
                last_write_value,
            });
        }
        if !expected.is_empty() {
            return Err(ApiError::Unavailable);
        }
        match combined.as_mut() {
            None => combined = Some((generation, runtime_state, points)),
            Some((prior_generation, prior_state, prior_points)) => {
                if *prior_generation != generation || *prior_state != runtime_state {
                    return Err(ApiError::Conflict);
                }
                prior_points.extend(points);
            }
        }
    }
    combined.ok_or(ApiError::Unavailable)
}

fn request_supervisor_discovery(
    request: SupervisorDiscoveryRequest,
) -> Result<(String, u64, Vec<DiscoveryObservation>), ApiError> {
    let body = serde_json::to_vec(&serde_json::json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": HOST_CONTROL_MUTATION_VERSION,
        "request_id": request.request_id,
        "operation": "discover_driver_instance",
        "payload": {
            "installation_id": request.installation_id,
            "project_id": request.project_id,
            "station_id": request.station_id,
            "driver_instance_id": request.driver_instance_id,
            "probe": request.probe
        }
    }))
    .map_err(|_| ApiError::Internal)?;
    let response = request
        .client
        .request(body, Duration::from_secs(17))
        .map_err(|_| ApiError::Unavailable)?;
    let response: serde_json::Value =
        serde_json::from_slice(&response).map_err(|_| ApiError::Unavailable)?;
    if response.get("contract").and_then(serde_json::Value::as_str) != Some(HOST_CONTROL_CONTRACT)
        || response.get("version").and_then(serde_json::Value::as_u64)
            != Some(HOST_CONTROL_MUTATION_VERSION)
        || response
            .get("request_id")
            .and_then(serde_json::Value::as_str)
            != Some(request.request_id.as_str())
        || response.get("ok").and_then(serde_json::Value::as_bool) != Some(true)
    {
        return Err(ApiError::Unavailable);
    }
    let result = response
        .get("result")
        .and_then(serde_json::Value::as_object)
        .ok_or(ApiError::Unavailable)?;
    let worker_id = result
        .get("worker_id")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 64)
        .ok_or(ApiError::Unavailable)?
        .to_owned();
    let runtime_generation = result
        .get("runtime_generation")
        .and_then(serde_json::Value::as_u64)
        .filter(|value| *value > 0)
        .ok_or(ApiError::Unavailable)?;
    let observations_value = result
        .get("observations")
        .cloned()
        .filter(serde_json::Value::is_array)
        .ok_or(ApiError::Unavailable)?;
    let observations: Vec<DiscoveryObservation> =
        serde_json::from_value(observations_value).map_err(|_| ApiError::Unavailable)?;
    if observations.len() > 256
        || observations.iter().any(|observation| {
            observation.source_driver_id != request.driver_instance_id
                || observation.protocol.0 != request.expected_protocol
        })
    {
        return Err(ApiError::Conflict);
    }
    Ok((worker_id, runtime_generation, observations))
}

fn request_supervisor_station_inventory(
    client: Arc<dyn HostControlRequestClient>,
    installation_id: &str,
    project_id: &str,
    station_id: &str,
    request_id: &str,
) -> Result<Vec<serde_json::Value>, ApiError> {
    let body = serde_json::to_vec(&serde_json::json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": HOST_CONTROL_VERSION,
        "request_id": request_id,
        "operation": "station_worker_inventory",
        "payload": {
            "installation_id": installation_id,
            "project_id": project_id,
            "station_id": station_id
        }
    }))
    .map_err(|_| ApiError::Internal)?;
    let response = client
        .request(body, Duration::from_secs(2))
        .map_err(|_| ApiError::Unavailable)?;
    let response: serde_json::Value =
        serde_json::from_slice(&response).map_err(|_| ApiError::Unavailable)?;
    if response.get("contract").and_then(serde_json::Value::as_str) != Some(HOST_CONTROL_CONTRACT)
        || response.get("version").and_then(serde_json::Value::as_u64) != Some(HOST_CONTROL_VERSION)
        || response
            .get("request_id")
            .and_then(serde_json::Value::as_str)
            != Some(request_id)
        || response.get("ok").and_then(serde_json::Value::as_bool) != Some(true)
    {
        return Err(ApiError::Unavailable);
    }
    let workers = response
        .get("result")
        .and_then(serde_json::Value::as_array)
        .ok_or(ApiError::Unavailable)?;
    let mut verified = Vec::with_capacity(workers.len());
    for worker in workers {
        if worker
            .get("installation_id")
            .and_then(serde_json::Value::as_str)
            != Some(installation_id)
            || worker.get("project_id").and_then(serde_json::Value::as_str) != Some(project_id)
            || worker.get("station_id").and_then(serde_json::Value::as_str) != Some(station_id)
            || worker
                .get("supervisor")
                .and_then(serde_json::Value::as_object)
                .is_none()
        {
            return Err(ApiError::Internal);
        }
        verified.push(worker.clone());
    }
    Ok(verified)
}

async fn runtime_points(
    State(state): State<ApiState>,
    Extension(principal): Extension<EngineeringPrincipal>,
    Path((project_id, application_id, station_id)): Path<(String, String, String)>,
) -> Result<Json<RuntimePointSnapshotDto>, ApiError> {
    validate_id(&project_id)?;
    validate_id(&application_id)?;
    validate_id(&station_id)?;
    require_project_or_station_access(&principal, &project_id, &station_id)?;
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
    let supervisor_key = SupervisorStationKey {
        project_id: key.project_id.clone(),
        application_id: key.application_id.clone(),
        station_id: key.station_id.clone(),
    };
    if let Some(supervisor) = state
        .supervisors
        .get(&supervisor_key)
        .map_err(|_| ApiError::Unavailable)?
    {
        let permit = state
            .read_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| ApiError::Unavailable)?;
        let station_id_for_request = key.station_id.clone();
        let project_id_for_request = key.project_id.clone();
        let installation_id_for_request = supervisor.installation_id.clone();
        let supervisor_client = supervisor.client;
        let task = task::spawn_blocking(move || {
            let _permit = permit;
            request_supervisor_station_point_snapshot(
                supervisor_client,
                &installation_id_for_request,
                &project_id_for_request,
                &station_id_for_request,
                point_ids,
            )
        });
        let (generation, runtime_state, points) = match time::timeout(READ_TIMEOUT, task).await {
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
        return Ok(Json(RuntimePointSnapshotDto {
            station_id: key.station_id,
            application_revision,
            station_revision,
            generation: Some(generation),
            runtime_state,
            points,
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
            last_write_value: entry.last_write_value.map(|write| {
                serde_json::json!({
                    "kind": write.kind,
                    "value": write.value,
                })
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

    struct FakeStopDriverHostClient;

    impl HostControlRequestClient for FakeStopDriverHostClient {
        fn request(&self, body: Vec<u8>, _timeout: Duration) -> io::Result<Vec<u8>> {
            let request: serde_json::Value = serde_json::from_slice(&body)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if request.get("operation").and_then(serde_json::Value::as_str)
                != Some("stop_driver_instance")
                || request
                    .pointer("/payload/driver_instance_id")
                    .and_then(serde_json::Value::as_str)
                    != Some("driver-bacnet")
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected Supervisor Stop request",
                ));
            }
            let request_id = request
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing request_id"))?;
            serde_json::to_vec(&serde_json::json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_MUTATION_VERSION,
                "request_id": request_id,
                "ok": true,
                "result": {
                    "state": "stopped",
                    "worker_id": "worker-bacnet"
                }
            }))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }
    }

    #[test]
    fn bacnet_stop_request_is_fenced_through_supervisor_and_requires_stopped_ack() {
        let result = request_supervisor_stop_driver_instance(
            Arc::new(FakeStopDriverHostClient),
            "install-a",
            "project-a",
            "station-a",
            "driver-bacnet",
            "request-stop-1",
        )
        .expect("Supervisor must confirm BACnet Worker Stop");

        assert_eq!(
            result.get("state").and_then(serde_json::Value::as_str),
            Some("stopped")
        );
        assert_eq!(
            result.get("worker_id").and_then(serde_json::Value::as_str),
            Some("worker-bacnet")
        );
    }

    use avic_engineering_core::{
        engineering_tree_service::EngineeringTreeReadService,
        project_model::{Application, ApplicationKind, ExecutionTarget, SystemProject},
        standard_logic_block_registry,
        station_model::{
            Device, DriverInstance, DriverManifest, Network, NetworkKind, Point, PointAccess,
            PointDirection, PointOwner, PointValueType, ProtocolId, QualitySemantics, ScalarType,
            Station, StationDomainDocument, TransportBinding, TransportKind, UnitDimension,
            STATION_MODEL_SCHEMA_VERSION,
        },
        transactional_engineering_store::{
            EngineeringConfigurationSnapshot, TransactionalEngineeringStore,
        },
    };
    use avic_system_runtime::{
        station_control_service::{StationMonotonicClock, StationRuntimeControlService},
        station_runtime::StationRuntime,
    };
    use axum::{body::to_bytes, http::Request as HttpRequest};
    use serde_json::json;
    use tempfile::{tempdir, TempDir};
    use tower::ServiceExt;

    #[test]
    fn station_file_read_requires_permission_and_exact_installation_project_station_grant() {
        let principal = EngineeringPrincipal::new_scoped(
            "engineer",
            [STATION_FILE_READ_SCOPE.to_owned()],
            ["installation-a".to_owned()],
            Vec::<String>::new(),
            [("project-a".to_owned(), "station-a".to_owned())],
        );

        assert!(principal.can_read_station_file_at("installation-a", "project-a", "station-a",));
        assert!(!principal.can_read_station_file_at("installation-b", "project-a", "station-a",));
        assert!(!principal.can_read_station_file_at("installation-a", "project-b", "station-a",));
        assert!(!principal.can_read_station_file_at("installation-a", "project-a", "station-b",));

        let without_permission = EngineeringPrincipal::new_scoped(
            "engineer",
            Vec::<String>::new(),
            ["installation-a".to_owned()],
            Vec::<String>::new(),
            [("project-a".to_owned(), "station-a".to_owned())],
        );
        assert!(!without_permission.can_read_station_file_at(
            "installation-a",
            "project-a",
            "station-a",
        ));
    }

    #[test]
    fn station_history_archive_recovers_publication_cursor_and_reads_legacy_records() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("history.jsonl");
        let identity = (
            "project".into(),
            "application".into(),
            "station".into(),
            "history".into(),
            "point".into(),
        );
        let legacy = StationHistorySampleRecord {
            project_id: "project".into(),
            application_id: "application".into(),
            station_id: "station".into(),
            history_id: "history".into(),
            point_id: "point".into(),
            station_generation: 1,
            point_generation: 1,
            point_sequence: 1,
            publication_event_id: 0,
            quality: "good".into(),
            value: json!(21.5),
            source_timestamp_ns: None,
            receive_timestamp_ns: 10,
            server_timestamp_ns: 11,
            source_id: "test".into(),
            status_flags: 0,
        };
        let encoded = serde_json::to_vec(&legacy).unwrap();
        let digest = Sha256::digest(encoded);
        let envelope = StationHistorySampleEnvelope {
            record: legacy,
            sha256: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        };
        let mut bytes = serde_json::to_vec(&envelope).unwrap();
        bytes.push(b'\n');
        std::fs::write(&path, bytes).unwrap();
        {
            let mut writer = StationHistorySampleWriter::open(&path, identity.clone()).unwrap();
            assert_eq!(writer.last_publication_event_id(), 0);
            let record = StationHistorySampleRecord {
                project_id: "project".into(),
                application_id: "application".into(),
                station_id: "station".into(),
                history_id: "history".into(),
                point_id: "point".into(),
                station_generation: 1,
                point_generation: 1,
                point_sequence: 2,
                publication_event_id: 500,
                quality: "good".into(),
                value: json!(22.0),
                source_timestamp_ns: None,
                receive_timestamp_ns: 12,
                server_timestamp_ns: 13,
                source_id: "test".into(),
                status_flags: 0,
            };
            assert!(writer.append(record).unwrap());
            let repeated_sequence = StationHistorySampleRecord {
                project_id: "project".into(),
                application_id: "application".into(),
                station_id: "station".into(),
                history_id: "history".into(),
                point_id: "point".into(),
                station_generation: 1,
                point_generation: 1,
                point_sequence: 2,
                publication_event_id: 501,
                quality: "good".into(),
                value: json!(22.0),
                source_timestamp_ns: None,
                receive_timestamp_ns: 14,
                server_timestamp_ns: 15,
                source_id: "test".into(),
                status_flags: 0,
            };
            assert!(writer.append(repeated_sequence).unwrap());
            assert_eq!(writer.last_publication_event_id(), 501);
            // Append a simulated torn tail through the writer's already-open
            // handle while it owns the exclusive archive lock. Release the lock
            // explicitly before reopening the archive below (Windows keeps the
            // byte-range lock until UnlockFileEx completes).
            writer.file.write_all(b"{torn-tail").unwrap();
            writer.file.sync_all().unwrap();
            // Closing the owner handle releases its exclusive byte-range lock
            // on both Windows and Unix. Explicit UnlockFileEx is not required
            // and can fail with ERROR_ACCESS_DENIED on Windows append handles.
            drop(writer);
        }
        let writer = StationHistorySampleWriter::open(&path, identity).unwrap();
        assert_eq!(writer.last_publication_event_id(), 501);
        // Windows denies a second read while the exclusive writer handle is live.
        drop(writer);
        assert!(std::fs::read(&path).unwrap().ends_with(b"\n"));
    }

    #[test]
    fn station_history_create_request_is_strict_and_station_scoped() {
        let request: CreateStationHistoryCommand = serde_json::from_value(json!({
            "transaction_id": "history-tx-2",
            "expected_parent_transaction": "manifest-tx-1",
            "history_id": "history.ahu01.supply_temp",
            "point_id": "point.ahu01.supply_temp"
        }))
        .expect("Station History creation command");
        assert_eq!(request.history_id, "history.ahu01.supply_temp");
        assert_eq!(request.point_id, "point.ahu01.supply_temp");
        assert!(
            serde_json::from_value::<CreateStationHistoryCommand>(json!({
                "transaction_id": "history-tx-2",
                "expected_parent_transaction": "manifest-tx-1",
                "history_id": "history.ahu01.supply_temp",
                "point_id": "point.ahu01.supply_temp",
                "station_id": "attacker-selected-station"
            }))
            .is_err()
        );
    }

    #[test]
    fn bacnet_niagara_writable_type_requires_verified_present_value_priority_array() {
        use std::collections::BTreeSet;
        let writable = BTreeSet::from([(1, 42), (4, 42), (14, 42)]);
        let mut candidate = bacnet_import_candidate(None);
        candidate.object_type = 1;
        candidate.object_instance = 42;
        candidate.niagara_type = "BNumericWritable".into();
        assert!(bacnet_scalar_matches_niagara_proposal(
            ScalarType::F32,
            1,
            85,
            4,
            Some("Real"),
            "BNumericWritable",
            None
        ));
        assert!(bacnet_import_candidate_is_writable(&candidate));
        assert!(bacnet_import_write_type_is_verified(&candidate, &writable));
        assert_eq!(
            bacnet_import_point_access(&candidate, &writable),
            PointAccess::ReadWrite
        );
        assert!(!bacnet_import_write_type_is_verified(
            &candidate,
            &BTreeSet::new()
        ));
        assert_eq!(
            bacnet_import_point_access(&candidate, &BTreeSet::new()),
            PointAccess::ReadOnly
        );
        candidate.niagara_type = "BNumericPoint".into();
        assert!(!bacnet_import_candidate_is_writable(&candidate));
        assert!(bacnet_import_write_type_is_verified(
            &candidate,
            &BTreeSet::new()
        ));
        assert_eq!(
            bacnet_import_point_access(&candidate, &writable),
            PointAccess::ReadOnly
        );
        // Writable scalar type must match the actual BACnet object write tag.
        candidate.niagara_type = "BNumericWritable".into();
        candidate.scalar = ScalarType::I32;
        assert!(!bacnet_import_write_type_is_verified(&candidate, &writable));
        candidate.scalar = ScalarType::F32;
        candidate.object_type = 4;
        assert!(!bacnet_import_write_type_is_verified(&candidate, &writable));
        assert_eq!(
            bacnet_import_point_access(&candidate, &writable),
            PointAccess::ReadOnly
        );
        candidate.niagara_type = "BBooleanWritable".into();
        candidate.scalar = ScalarType::Bool;
        candidate.object_type = 4;
        assert!(bacnet_import_write_type_is_verified(&candidate, &writable));
        candidate.niagara_type = "BEnumWritable".into();
        candidate.scalar = ScalarType::I32;
        candidate.object_type = 14;
        assert!(bacnet_import_write_type_is_verified(&candidate, &writable));
        candidate.property_id = 117;
        assert!(!bacnet_import_write_type_is_verified(&candidate, &writable));
        candidate.property_id = 85;
        candidate.array_index = Some(1);
        assert!(!bacnet_import_write_type_is_verified(&candidate, &writable));
    }

    #[test]
    fn bacnet_string_writable_is_rejected_until_character_string_write_path_exists() {
        // BStringPoint remains a valid read-only engineering type. BStringWritable
        // must not be accepted as ReadWrite while CommandValue, command-channel
        // validation and the C worker only support numeric/boolean/enumerated writes.
        assert!(!bacnet_scalar_matches_niagara_proposal(
            ScalarType::String,
            40,
            85,
            7,
            Some("CharacterString"),
            "BStringWritable",
            None,
        ));
    }

    #[test]
    fn bacnet_priority_probe_grants_write_only_to_present_value_scalar_binding() {
        use std::collections::BTreeSet;

        let writable = BTreeSet::from([(1, 42)]);
        let candidate = |property_id, array_index| BacnetPointImportCandidate {
            id: "point".into(),
            name: "Point".into(),
            object_type: 1,
            object_instance: 42,
            property_id,
            array_index,
            niagara_type: "BNumericWritable".into(),
            scalar: ScalarType::F32,
            dimension: UnitDimension::Dimensionless,
            unit_code: "none".into(),
        };

        assert_eq!(
            bacnet_import_point_access(&candidate(85, None), &writable),
            PointAccess::ReadWrite
        );
        assert_eq!(
            bacnet_import_point_access(&candidate(85, Some(1)), &writable),
            PointAccess::ReadOnly
        );
        assert_eq!(
            bacnet_import_point_access(&candidate(117, None), &writable),
            PointAccess::ReadOnly
        );
        assert_eq!(
            bacnet_import_point_access(&candidate(85, None), &BTreeSet::new()),
            PointAccess::ReadOnly
        );
    }

    fn bacnet_import_candidate(array_index: Option<u32>) -> BacnetPointImportCandidate {
        BacnetPointImportCandidate {
            id: "space.temp".into(),
            name: "Space Temperature".into(),
            object_type: 0,
            object_instance: 7,
            property_id: 85,
            array_index,
            niagara_type: "BNumericPoint".into(),
            scalar: ScalarType::F64,
            dimension: UnitDimension::Temperature,
            unit_code: "degC".into(),
        }
    }

    #[test]
    fn bacnet_schedule_discovery_request_is_device_scoped_and_rejects_extra_fields() {
        let request: BacnetScheduleDiscoverCommand = serde_json::from_value(
            serde_json::json!({"device_instance": 123, "offset": 0, "limit": 8}),
        )
        .expect("Schedule Import is device-scoped");
        assert_eq!(request.device_instance, 123);
        assert!(serde_json::from_value::<BacnetScheduleDiscoverCommand>(
            serde_json::json!({"device_instance": 123, "offset": 0, "limit": 8, "object_type": 17})
        )
        .is_err());
    }

    #[test]
    fn bacnet_calendar_details_request_is_object_scoped_and_rejects_arbitrary_properties() {
        let request: BacnetCalendarDetailsCommand = serde_json::from_value(serde_json::json!({
            "device_instance": 123,
            "object_instance": 4,
            "offset": 8,
            "limit": 8
        }))
        .expect("Calendar Date_List page request");
        assert_eq!(request.device_instance, 123);
        assert_eq!(request.object_instance, 4);
        assert_eq!(request.offset, 8);
        assert_eq!(request.limit, 8);
        assert!(
            serde_json::from_value::<BacnetCalendarDetailsCommand>(serde_json::json!({
                "device_instance": 123,
                "object_instance": 4,
                "offset": 0,
                "limit": 8,
                "property_id": 23
            }))
            .is_err()
        );
    }

    #[test]
    fn bacnet_schedule_import_request_is_strict_and_bounded() {
        let request: BacnetScheduleImportCommand = serde_json::from_value(serde_json::json!({
            "transaction_id": "generation-2",
            "device_id": "device-1",
            "schedule_id": "bacnet.schedule.1001.7",
            "schedule_name": "Occupied Schedule",
            "device_instance": 1001,
            "object_instance": 7
        }))
        .expect("Schedule import request");
        assert_eq!(request.device_instance, 1001);
        assert_eq!(request.object_instance, 7);
        assert_eq!(request.device_id, "device-1");
        assert!(
            serde_json::from_value::<BacnetScheduleImportCommand>(serde_json::json!({
                "transaction_id": "generation-2",
                "device_id": "device-1",
                "schedule_id": "bacnet.schedule.1001.7",
                "schedule_name": "Occupied Schedule",
                "device_instance": 1001,
                "object_instance": 7,
                "force_overwrite": true
            }))
            .is_err()
        );
    }

    #[test]
    fn bacnet_real_write_rejects_values_outside_finite_float32_wire_range() {
        assert!(!valid_bacnet_point_write_value(
            1,
            &json!({"kind": "real", "value": f64::MAX})
        ));
        assert!(!valid_bacnet_point_write_value(
            2,
            &json!({"kind": "real", "value": f64::INFINITY})
        ));
        assert!(valid_bacnet_point_write_value(
            1,
            &json!({"kind": "real", "value": f64::from(f32::MAX)})
        ));
    }

    #[test]
    fn bacnet_multistate_present_value_rejects_zero_and_accepts_positive_states() {
        for object_type in [14, 19] {
            assert!(!valid_bacnet_point_write_value(
                object_type,
                &json!({"kind": "enumerated", "value": 0})
            ));
            assert!(valid_bacnet_point_write_value(
                object_type,
                &json!({"kind": "enumerated", "value": 3})
            ));
            assert!(!valid_bacnet_point_write_value(
                object_type,
                &json!({"kind": "enumerated", "value": -1})
            ));
            assert!(!valid_bacnet_point_write_value(
                object_type,
                &json!({"kind": "enumerated", "value": "0"})
            ));
            assert!(!valid_bacnet_point_write_value(
                object_type,
                &json!({"kind": "real", "value": 0.0})
            ));
        }
    }

    #[test]
    fn bacnet_point_write_keeps_type_and_finite_value_validation() {
        assert!(valid_bacnet_point_write_value(
            1,
            &json!({"kind": "real", "value": 0.0})
        ));
        assert!(valid_bacnet_point_write_value(
            4,
            &json!({"kind": "boolean", "value": false})
        ));
        assert!(!valid_bacnet_point_write_value(
            19,
            &json!({"kind": "enumerated", "value": 0})
        ));
        assert!(valid_bacnet_point_write_value(
            19,
            &json!({"kind": "enumerated", "value": 1})
        ));
        assert!(!valid_bacnet_point_write_value(
            19,
            &json!({"kind": "enumerated", "value": 1, "unexpected": true})
        ));
        assert!(!valid_bacnet_point_write_value(
            99,
            &json!({"kind": "enumerated", "value": 0})
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bacnet_schedule_import_reads_and_commits_the_complete_schedule_to_station() {
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                std::sync::Arc::new(FakeBacnetScheduleImportHostClient {
                    include_calendar_reference: false,
                }),
            )
            .unwrap();
        let (app, root) = fixture_router_with_protocol(supervisors, "bacnet");
        let principal = EngineeringPrincipal::new_scoped(
            "schedule-engineer",
            [DRIVER_CONFIGURE_SCOPE.to_owned()],
            ["host-a".to_owned()],
            ["site-a".to_owned()],
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let body = serde_json::json!({
            "transaction_id": "generation-2",
            "device_id": "device-simulator",
            "schedule_id": "bacnet.schedule.1234.7",
            "schedule_name": "Occupied Schedule",
            "device_instance": 1234,
            "object_instance": 7
        });
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-bacnet/schedules/import")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let registry = standard_logic_block_registry().unwrap();
        let store = TransactionalEngineeringStore::open(root.path()).unwrap();
        let (generation, snapshot, actor) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-2");
        assert_eq!(actor, "schedule-engineer");
        let schedule = &snapshot.stations[0].stations[0].bacnet_schedules[0];
        assert_eq!(schedule.id, "bacnet.schedule.1234.7");
        assert_eq!(schedule.value_kind, BacnetScheduleValueKind::Boolean);
        assert_eq!(schedule.present_value.as_ref().unwrap()["value"], true);
        assert_eq!(
            schedule.reference_list.as_ref().unwrap()["value"],
            serde_json::json!([])
        );
        assert_eq!(schedule.exception_count, 2);
        assert_eq!(schedule.exception_events.len(), 2);
        assert_eq!(schedule.exception_events[0]["array_index"], 1);
        assert_eq!(schedule.exception_events[1]["array_index"], 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bacnet_schedule_import_reads_calendar_date_list_and_commits_both_atomically() {
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                std::sync::Arc::new(FakeBacnetScheduleImportHostClient {
                    include_calendar_reference: true,
                }),
            )
            .unwrap();
        let (app, root) = fixture_router_with_protocol(supervisors, "bacnet");
        let principal = EngineeringPrincipal::new_scoped(
            "schedule-engineer",
            [DRIVER_CONFIGURE_SCOPE.to_owned()],
            ["host-a".to_owned()],
            ["site-a".to_owned()],
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let body = serde_json::json!({
            "transaction_id": "generation-calendar-2",
            "device_id": "device-simulator",
            "schedule_id": "bacnet.schedule.1234.7",
            "schedule_name": "Occupied Schedule",
            "device_instance": 1234,
            "object_instance": 7,
            "calendars": [{
                "calendar_id": "bacnet.calendar.1234.4",
                "calendar_name": "Holiday Calendar",
                "object_instance": 4,
                "description": "Site holidays"
            }]
        });
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-bacnet/schedules/import")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response_body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let response_json: serde_json::Value = serde_json::from_slice(&response_body).unwrap();
        assert_eq!(
            response_json["calendar_ids"],
            serde_json::json!(["bacnet.calendar.1234.4"])
        );

        let registry = standard_logic_block_registry().unwrap();
        let store = TransactionalEngineeringStore::open(root.path()).unwrap();
        let (generation, snapshot, actor) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-calendar-2");
        assert_eq!(actor, "schedule-engineer");
        let station = &snapshot.stations[0].stations[0];
        assert_eq!(station.bacnet_calendars.len(), 1);
        assert_eq!(station.bacnet_calendars[0].object_instance, 4);
        assert_eq!(
            station.bacnet_calendars[0].entries[0]["value"]["value"]["day"],
            25
        );
        assert_eq!(station.bacnet_schedules.len(), 1);
        assert_eq!(
            station.bacnet_schedules[0].exception_events[0]["typed_value"]["value"]["period"]
                ["value"]["instance"],
            4
        );
        assert_eq!(station.revision, 2);
        assert_eq!(snapshot.stations[0].revision, 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bacnet_calendar_import_persists_only_after_complete_date_list_read() {
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                std::sync::Arc::new(FakeBacnetScheduleImportHostClient {
                    include_calendar_reference: false,
                }),
            )
            .unwrap();
        let (app, root) = fixture_router_with_protocol(supervisors, "bacnet");
        let principal = EngineeringPrincipal::new_scoped(
            "calendar-engineer",
            [DRIVER_CONFIGURE_SCOPE.to_owned()],
            ["host-a".to_owned()],
            ["site-a".to_owned()],
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let body = serde_json::json!({
            "transaction_id": "generation-calendar-only",
            "device_id": "device-simulator",
            "calendar_id": "bacnet.calendar.1234.4",
            "calendar_name": "Holiday Calendar",
            "device_instance": 1234,
            "object_instance": 4,
            "description": "Site holidays"
        });
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-bacnet/schedules/calendars/import")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response_body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let response_json: serde_json::Value = serde_json::from_slice(&response_body).unwrap();
        assert_eq!(response_json["calendar_id"], "bacnet.calendar.1234.4");

        let registry = standard_logic_block_registry().unwrap();
        let store = TransactionalEngineeringStore::open(root.path()).unwrap();
        let (generation, snapshot, _) = store.load_current(&registry).unwrap().unwrap();
        assert_eq!(generation, "generation-calendar-only");
        let station = &snapshot.stations[0].stations[0];
        assert_eq!(station.bacnet_calendars.len(), 1);
        assert!(station.bacnet_schedules.is_empty());
        assert_eq!(station.bacnet_calendars[0].entries.len(), 1);
        assert_eq!(station.revision, 2);
    }

    #[test]
    fn bacnet_schedule_exception_pages_must_be_complete_and_contiguous() {
        let first_page = vec![
            serde_json::json!({"array_index": 1, "status": "success", "typed_value": {"value": true}}),
            serde_json::json!({"array_index": 2, "status": "success", "typed_value": {"value": false}}),
        ];
        assert!(valid_bacnet_schedule_exception_page(&first_page, 0));
        assert!(valid_bacnet_schedule_exception_page(
            &[
                serde_json::json!({"array_index": 3, "status": "success", "typed_value": {"value": true}})
            ],
            2
        ));
        assert!(!valid_bacnet_schedule_exception_page(
            &[
                serde_json::json!({"array_index": 4, "status": "success", "typed_value": {"value": true}})
            ],
            2
        ));
        assert!(!valid_bacnet_schedule_exception_page(
            &[serde_json::json!({"array_index": 1, "status": "read_error"})],
            0
        ));
        assert!(!valid_bacnet_schedule_exception_page(
            &[serde_json::json!({"array_index": 1, "status": "success", "typed_value": null})],
            0
        ));
    }

    #[test]
    fn bacnet_schedule_details_request_requires_bounded_exception_page() {
        let request: BacnetScheduleDetailsCommand = serde_json::from_value(serde_json::json!({
            "device_instance": 123,
            "object_instance": 9,
            "exception_offset": 16,
            "exception_limit": 8
        }))
        .expect("Schedule details request");
        assert_eq!(request.device_instance, 123);
        assert_eq!(request.object_instance, 9);
        assert_eq!(request.exception_offset, 16);
        assert_eq!(request.exception_limit, 8);
        assert!(
            serde_json::from_value::<BacnetScheduleDetailsCommand>(serde_json::json!({
                "device_instance": 123,
                "object_instance": 9,
                "exception_offset": 513,
                "exception_limit": 8
            }))
            .is_ok(),
            "HTTP bounds are validated by the handler"
        );
        assert!(
            serde_json::from_value::<BacnetScheduleDetailsCommand>(serde_json::json!({
                "device_instance": 123,
                "object_instance": 9,
                "exception_offset": 0,
                "exception_limit": 8,
                "property_id": 123
            }))
            .is_err(),
            "request must not allow arbitrary BACnet property probes"
        );
    }

    #[test]
    fn bacnet_html5_import_accepts_string_point_for_unindexed_array_property() {
        let candidate = bacnet_import_candidate(None);
        let mut string_candidate = candidate.clone();
        string_candidate.niagara_type = "BStringPoint".into();
        string_candidate.scalar = ScalarType::String;
        let discovered = serde_json::json!({
            "object_type": 0,
            "object_instance": 7,
            "properties": [{
                "property_id": 87,
                "status": "success",
                "property_metadata": {
                    "is_array": true,
                    "asn_type": -2,
                    "niagara_type": "bacnet:BacnetPriorityValue"
                },
                "typed_value": [
                    {"value_type": "unsigned", "value": 8},
                    {"value_type": "unsigned", "value": 16}
                ]
            }]
        });
        string_candidate.property_id = 87;
        assert!(validate_bacnet_import_property(&string_candidate, &discovered, None).is_ok());
    }

    #[test]
    fn bacnet_import_uses_unknown_proprietary_string_fallback_without_metadata() {
        let candidate = bacnet_import_candidate(None);
        let discovered = serde_json::json!({
            "object_type": 0,
            "object_instance": 7,
            "properties": [{
                "property_id": 85,
                "status": "success",
                "property_metadata": {"is_array": false, "asn_type": 4}
            }]
        });
        assert!(validate_bacnet_import_property(&candidate, &discovered, None).is_ok());

        let unreadable = serde_json::json!({
            "object_type": 0,
            "object_instance": 7,
            "properties": [{
                "property_id": 85,
                "status": "read_error",
                "property_metadata": {"is_array": false, "asn_type": 4}
            }]
        });
        assert!(
            validate_bacnet_import_property(&candidate, &unreadable, None).is_ok(),
            "Niagara Learn uses known PropertyInfo even when the current read fails"
        );

        let unknown = serde_json::json!({
            "object_type": 0,
            "object_instance": 7,
            "properties": [{
                "property_id": 85,
                "status": "success"
            }]
        });
        let mut string_candidate = candidate.clone();
        string_candidate.niagara_type = "BStringPoint".into();
        string_candidate.scalar = ScalarType::String;
        assert!(validate_bacnet_import_property(&string_candidate, &unknown, None).is_ok());
        assert!(
            validate_bacnet_import_property(&candidate, &unknown, None).is_err(),
            "Niagara HTML5 unknown PropertyInfo uses ASN -6 and String candidates"
        );

        let missing_property = serde_json::json!({
            "object_type": 0,
            "object_instance": 7,
            "properties": [{
                "property_id": 111,
                "status": "success",
                "property_metadata": {"is_array": false, "asn_type": 4}
            }]
        });
        assert!(validate_bacnet_import_property(&candidate, &missing_property, None).is_err());
    }

    #[test]
    fn bacnet_import_rejects_a_scalar_type_that_disagrees_with_niagara_property_info() {
        let candidate = bacnet_import_candidate(None);
        let discovered = serde_json::json!({
            "object_type": 0,
            "object_instance": 7,
            "properties": [{
                "property_id": 85,
                "status": "success",
                "property_metadata": {"is_array": false, "asn_type": 1}
            }]
        });
        assert!(validate_bacnet_import_property(&candidate, &discovered, None).is_err());

        let mut boolean_candidate = candidate.clone();
        boolean_candidate.niagara_type = "BBooleanPoint".into();
        boolean_candidate.scalar = ScalarType::Bool;
        assert!(validate_bacnet_import_property(&boolean_candidate, &discovered, None).is_ok());

        let mut wrong_point_type = candidate.clone();
        wrong_point_type.niagara_type = "BStringPoint".into();
        assert!(validate_bacnet_import_property(&wrong_point_type, &discovered, None).is_err());

        let mut writable_point = candidate;
        writable_point.niagara_type = "BNumericWritable".into();
        assert!(validate_bacnet_import_property(&writable_point, &discovered, None).is_err());
    }

    #[test]
    fn bacnet_import_uses_property_info_when_present_value_read_fails() {
        let candidate = bacnet_import_candidate(None);
        let discovered = serde_json::json!({
            "object_type": 0,
            "object_instance": 7,
            "properties": [{
                "property_id": 85,
                "status": "read_error",
                "property_metadata": {"is_array": false, "asn_type": 4}
            }]
        });
        assert!(
            validate_bacnet_import_property(&candidate, &discovered, None).is_ok(),
            "Niagara PointLearn derives candidate types from PropertyInfo, not the live read value"
        );
    }

    #[test]
    fn bacnet_import_uses_niagara_asn_type_proposal_families() {
        let candidate = bacnet_import_candidate(None);
        let discovered = |asn_type| {
            serde_json::json!({
                "object_type": 0,
                "object_instance": 7,
                "properties": [{
                    "property_id": 85,
                    "status": "success",
                    "property_metadata": {"is_array": false, "asn_type": asn_type}
                }]
            })
        };

        // Niagara appends StringPoint/StringWritable for every supported
        // scalar ASN family, including families without numeric proposals.
        let mut string_candidate = candidate.clone();
        string_candidate.niagara_type = "BStringPoint".into();
        string_candidate.scalar = ScalarType::String;
        assert!(validate_bacnet_import_property(&string_candidate, &discovered(10), None).is_ok());
        assert!(validate_bacnet_import_property(&string_candidate, &discovered(7), None).is_ok());

        // ASN 6 has no numeric proposal; only its String proposal is valid.
        assert!(validate_bacnet_import_property(&candidate, &discovered(6), None).is_err());
        assert!(bacnet_scalar_matches_niagara_proposal(
            ScalarType::String,
            0,
            85,
            -2,
            None,
            "BStringPoint",
            Some(2),
        ));
    }

    #[test]
    fn bacnet_import_rejects_property_from_another_object() {
        let candidate = bacnet_import_candidate(None);
        let discovered = serde_json::json!({
            "object_type": 0,
            "object_instance": 8,
            "properties": [{
                "property_id": 85,
                "status": "success",
                "property_metadata": {"is_array": false, "asn_type": 4}
            }]
        });
        assert!(validate_bacnet_import_property(&candidate, &discovered, None).is_err());
    }

    #[test]
    fn bacnet_import_requires_the_selected_array_element_to_exist() {
        let candidate = bacnet_import_candidate(Some(2));
        let discovered = serde_json::json!({
            "object_type": 0,
            "object_instance": 7,
            "properties": [{
                "property_id": 85,
                "status": "success",
                "property_metadata": {"is_array": true, "asn_type": -2}
            }]
        });
        let readable = serde_json::json!({
            "property_id": 85,
            "element_count": 3,
            "elements": [
                {"array_index": 1, "status": "success"},
                {"array_index": 2, "status": "success"},
                {"array_index": 3, "status": "success"}
            ]
        });
        assert!(validate_bacnet_import_property(&candidate, &discovered, Some(&readable)).is_ok());

        let mut string_candidate = candidate.clone();
        string_candidate.niagara_type = "BStringPoint".into();
        string_candidate.scalar = ScalarType::String;
        assert!(
            validate_bacnet_import_property(&string_candidate, &discovered, Some(&readable))
                .is_ok(),
            "Niagara PointLearn proposes StringPoint for readable ARRAY elements"
        );

        let unreadable = serde_json::json!({
            "property_id": 85,
            "element_count": 3,
            "elements": [
                {"array_index": 1, "status": "success"},
                {"array_index": 2, "status": "read_error"},
                {"array_index": 3, "status": "success"}
            ]
        });
        assert!(
            validate_bacnet_import_property(&candidate, &discovered, Some(&unreadable)).is_ok(),
            "Niagara Learn keeps an array element available even when its value read fails"
        );

        let out_of_range = serde_json::json!({
            "property_id": 85,
            "element_count": 1,
            "elements": [{"array_index": 1, "status": "success"}]
        });
        assert!(
            validate_bacnet_import_property(&candidate, &discovered, Some(&out_of_range)).is_err()
        );
    }

    #[test]
    fn bacnet_import_rejects_array_index_zero_as_a_point() {
        let candidate = bacnet_import_candidate(Some(0));
        let discovered = serde_json::json!({
            "object_type": 0,
            "object_instance": 7,
            "properties": [{
                "property_id": 85,
                "status": "success",
                "property_metadata": {"is_array": true, "asn_type": -2}
            }]
        });
        let array = serde_json::json!({
            "property_id": 85,
            "element_count": 3,
            "elements": []
        });
        assert!(validate_bacnet_import_property(&candidate, &discovered, Some(&array)).is_err());
    }

    fn fixture_router() -> (Router, TempDir) {
        fixture_router_with_supervisors(SupervisorWorkerRegistry::new())
    }

    fn fixture_router_with_supervisors(supervisors: SupervisorWorkerRegistry) -> (Router, TempDir) {
        fixture_router_with_protocol(supervisors, "modbus")
    }

    #[cfg(unix)]
    pub(super) fn fixture_router_with_protocol_for_e2e(
        supervisors: SupervisorWorkerRegistry,
        protocol: &str,
    ) -> (Router, TempDir) {
        fixture_router_with_protocol(supervisors, protocol)
    }

    fn fixture_router_with_protocol(
        supervisors: SupervisorWorkerRegistry,
        protocol: &str,
    ) -> (Router, TempDir) {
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
                "http-fixture-generation-1",
                None,
                &EngineeringConfigurationSnapshot {
                    project,
                    stations: vec![StationDomainDocument {
                        schema_version: STATION_MODEL_SCHEMA_VERSION,
                        project_id: "site-a".into(),
                        application_id: "scada-app".into(),
                        application_revision: 1,
                        revision: 1,
                        driver_catalog: vec![DriverManifest {
                            id: format!("{protocol}-tcp"),
                            version: 1,
                            protocol: ProtocolId(protocol.to_owned()),
                            supported_transports: vec![TransportKind::Ip],
                        }],
                        stations: vec![Station {
                            id: "station-a".into(),
                            name: "Main Station".into(),
                            revision: 1,
                            networks: vec![Network {
                                id: format!("network-{protocol}"),
                                name: format!("{protocol} LAN"),
                                revision: 1,
                                kind: NetworkKind::Ip,
                                configuration: None,
                                drivers: vec![DriverInstance {
                                    id: format!("driver-{protocol}"),
                                    name: format!("{protocol} TCP"),
                                    revision: 1,
                                    manifest_id: format!("{protocol}-tcp"),
                                    manifest_version: 1,
                                    transport: TransportBinding::Ip {
                                        host: "127.0.0.1".into(),
                                        port: 15020,
                                    },
                                    protocol_configuration: Some(
                                        avic_engineering_core::driver_protocol_config::DriverProtocolConfiguration::Unconfigured {
                                            protocol_id: protocol.to_owned(),
                                            transport: avic_engineering_core::station_model::TransportKind::Ip,
                                        },
                                    ),
                                    bacnet_ports: vec![],
                                    devices: vec![Device {
                                        id: "device-simulator".into(),
                                        name: "AVIC Modbus Simulator".into(),
                                        revision: 1,
                                        protocol_address: if protocol == "bacnet" {
                                            "127.0.0.1:47808/device-instance/1234".into()
                                        } else {
                                            "127.0.0.1:15020/unit/7".into()
                                        },
                                        port_id: None,
                                        origin: avic_engineering_core::station_model::DeviceOrigin::Unknown,
                                        verified_identity: None,
                                    }],
                                }],
                            }],
                            points: vec![
                                Point {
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
                                    bacnet_proxy: None,
                                },
                                Point {
                                    id: if protocol == "modbus" {
                                        "modbus.holding.40001".into()
                                    } else {
                                        format!("{protocol}.point.40001")
                                    },
                                    name: "Supply Air Temperature".into(),
                                    revision: 1,
                                    value_type: PointValueType {
                                        scalar: ScalarType::F64,
                                        dimension: UnitDimension::Temperature,
                                        unit_code: "degC".into(),
                                    },
                                    direction: PointDirection::Input,
                                    access: PointAccess::ReadOnly,
                                    owner: PointOwner::Physical {
                                        network_id: format!("network-{protocol}"),
                                        driver_id: format!("driver-{protocol}"),
                                        device_id: "device-simulator".into(),
                                        source_binding: "holding_register:40001".into(),
                                    },
                                    quality_semantics: QualitySemantics::ReportedBySource,
                                    bacnet_proxy: None,
                                },
                            ],
                            interlocks: vec![],
                            bacnet_schedules: vec![],
                            bacnet_calendars: vec![],
                            bacnet_notification_classes: vec![],
                            bacnet_event_enrollments: vec![],
                            bacnet_trend_logs: vec![],
                        }],
                        discovery_inbox: vec![],
                    }],
                    bindings: vec![],
                },
                "test-engineer",
                &registry,
            )
            .unwrap();
        (
            router_with_transactional_store_and_supervisor_registry(
                store,
                registry,
                RuntimeStationRegistry::new(),
                supervisors,
            ),
            root,
        )
    }

    #[cfg(unix)]
    struct FakeBacnetScheduleImportHostClient {
        include_calendar_reference: bool,
    }

    #[cfg(unix)]
    impl HostControlRequestClient for FakeBacnetScheduleImportHostClient {
        fn request(&self, body: Vec<u8>, _timeout: Duration) -> io::Result<Vec<u8>> {
            let request: serde_json::Value = serde_json::from_slice(&body)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            let operation = request.get("operation").and_then(serde_json::Value::as_str);
            if operation == Some("read_bacnet_calendar_details") {
                if request
                    .pointer("/payload/device_instance")
                    .and_then(serde_json::Value::as_u64)
                    != Some(1234)
                    || request
                        .pointer("/payload/object_instance")
                        .and_then(serde_json::Value::as_u64)
                        != Some(4)
                    || request
                        .pointer("/payload/offset")
                        .and_then(serde_json::Value::as_u64)
                        != Some(0)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected BACnet Calendar detail request",
                    ));
                }
                let request_id = request
                    .get("request_id")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "missing request_id")
                    })?;
                return serde_json::to_vec(&serde_json::json!({
                    "contract": HOST_CONTROL_CONTRACT,
                    "version": HOST_CONTROL_MUTATION_VERSION,
                    "request_id": request_id,
                    "ok": true,
                    "result": {
                        "worker_id": "bacnet-schedule-worker",
                        "runtime_generation": 41,
                        "result": {
                            "device_instance": 1234,
                            "object_instance": 4,
                            "entry_count": 1,
                            "entry_offset": 0,
                            "entry_next_offset": 1,
                            "entry_complete": true,
                            "entries": [{
                                "array_index": 1,
                                "status": "success",
                                "typed_value": {
                                    "value_type": "calendar_entry",
                                    "value": {
                                        "kind": "date",
                                        "value": {
                                            "year": 255,
                                            "month": 12,
                                            "day": 25,
                                            "weekday": 255
                                        }
                                    }
                                }
                            }]
                        }
                    }
                }))
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
            }
            if operation != Some("read_bacnet_schedule_details")
                || request
                    .pointer("/payload/device_instance")
                    .and_then(serde_json::Value::as_u64)
                    != Some(1234)
                || request
                    .pointer("/payload/object_instance")
                    .and_then(serde_json::Value::as_u64)
                    != Some(7)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected BACnet Schedule detail request",
                ));
            }
            let request_id = request
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing request_id"))?;
            let offset = request
                .pointer("/payload/exception_offset")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "missing exception_offset")
                })?;
            let (exception_events, exception_next_offset, exception_complete) = match offset {
                0 => (
                    vec![serde_json::json!({
                        "array_index": 1,
                        "status": "success",
                        "typed_value": {
                            "value_type": "special_event",
                            "value": {
                                "period": if self.include_calendar_reference {
                                    serde_json::json!({
                                        "kind": "calendar_reference",
                                        "value": {"object_type": 6, "instance": 4}
                                    })
                                } else {
                                    serde_json::json!({
                                        "kind": "date",
                                        "value": {
                                            "year": 126,
                                            "month": 12,
                                            "day": 24,
                                            "weekday": 4
                                        }
                                    })
                                },
                                "time_values": [{
                                    "time": {"hour": 8, "minute": 0, "second": 0, "hundredths": 0},
                                    "value": {"value_type": "boolean", "value": false}
                                }],
                                "priority": 16
                            }
                        }
                    })],
                    1,
                    false,
                ),
                1 => (
                    vec![serde_json::json!({
                        "array_index": 2,
                        "status": "success",
                        "typed_value": {
                            "value_type": "special_event",
                            "value": {
                                "period": {
                                    "kind": "date",
                                    "value": {
                                        "year": 126,
                                        "month": 12,
                                        "day": 31,
                                        "weekday": 4
                                    }
                                },
                                "time_values": [{
                                    "time": {"hour": 8, "minute": 0, "second": 0, "hundredths": 0},
                                    "value": {"value_type": "boolean", "value": true}
                                }],
                                "priority": 16
                            }
                        }
                    })],
                    2,
                    true,
                ),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected exception page",
                    ))
                }
            };
            serde_json::to_vec(&serde_json::json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_MUTATION_VERSION,
                "request_id": request_id,
                "ok": true,
                "result": {
                    "worker_id": "bacnet-schedule-worker",
                    "runtime_generation": 41,
                    "result": {
                        "device_instance": 1234,
                        "object_instance": 7,
                        "protocol_revision": 4,
                        "schedule_default": {
                            "property_id": 174,
                            "status": "success",
                            "typed_value": {"value_type": "boolean", "value": false}
                        },
                        "present_value": {
                            "property_id": 85,
                            "status": "success",
                            "typed_value": {"value_type": "boolean", "value": true}
                        },
                        "weekly_schedule": {
                            "property_id": 123,
                            "status": "success",
                            "typed_value": {"value_type": "weekly_schedule", "value": [[], [], [], [], [], [], []]}
                        },
                        "reference_list": {
                            "property_id": 54,
                            "status": "success",
                            "typed_value": {"value_type": "sequence", "value": []}
                        },
                        "exception_count": 2,
                        "exception_offset": offset,
                        "exception_next_offset": exception_next_offset,
                        "exception_complete": exception_complete,
                        "exception_events": exception_events
                    }
                }
            }))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }
    }

    struct FakeDiscoveryHostClient;

    impl HostControlRequestClient for FakeDiscoveryHostClient {
        fn request(&self, body: Vec<u8>, _timeout: Duration) -> io::Result<Vec<u8>> {
            let request: serde_json::Value = serde_json::from_slice(&body)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if request.get("operation").and_then(serde_json::Value::as_str)
                != Some("discover_driver_instance")
                || request
                    .pointer("/payload/probe/protocol")
                    .and_then(serde_json::Value::as_str)
                    != Some("modbus-tcp")
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected Supervisor discovery request",
                ));
            }
            let request_id = request
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing request_id"))?;
            serde_json::to_vec(&serde_json::json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_MUTATION_VERSION,
                "request_id": request_id,
                "ok": true,
                "result": {
                    "worker_id": "12345678-1234-4234-8234-123456789abc",
                    "runtime_generation": 9,
                    "observations": [{
                        "id": "http-modbus-observation-1",
                        "source_driver_id": "driver-modbus",
                        "protocol": "modbus",
                        "protocol_address": "127.0.0.1:15020/unit/8",
                        "origin": "simulator",
                        "observed_at_unix_ms": 1800000000000u64,
                        "confidence_basis_points": 5000,
                        "identity_evidence": []
                    }]
                }
            }))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }
    }

    struct FakeBacnetDiscoveryHostClient;

    impl HostControlRequestClient for FakeBacnetDiscoveryHostClient {
        fn request(&self, body: Vec<u8>, _timeout: Duration) -> io::Result<Vec<u8>> {
            let request: serde_json::Value = serde_json::from_slice(&body)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            let probe = request
                .pointer("/payload/probe")
                .and_then(serde_json::Value::as_object);
            let valid_probe = probe.is_some_and(|probe| {
                probe.len() == 4
                    && probe
                        .get("low_device_instance")
                        .and_then(serde_json::Value::as_u64)
                        == Some(0)
                    && probe
                        .get("high_device_instance")
                        .and_then(serde_json::Value::as_u64)
                        == Some(4_194_303)
                    && probe.get("timeout_ms").and_then(serde_json::Value::as_u64) == Some(1_000)
                    && probe.get("max_devices").and_then(serde_json::Value::as_u64) == Some(32)
            });
            if request.get("operation").and_then(serde_json::Value::as_str)
                != Some("discover_driver_instance")
                || !valid_probe
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected BACnet Supervisor discovery request",
                ));
            }
            let request_id = request
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing request_id"))?;
            serde_json::to_vec(&serde_json::json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_MUTATION_VERSION,
                "request_id": request_id,
                "ok": true,
                "result": {
                    "worker_id": "bacnet-worker-0001",
                    "runtime_generation": 12,
                    "observations": [{
                        "id": "bacnet-observation-1",
                        "source_driver_id": "driver-bacnet",
                        "protocol": "bacnet",
                        "protocol_address": "192.0.2.10/device/1234",
                        "origin": "unknown",
                        "observed_at_unix_ms": 1800000000000u64,
                        "confidence_basis_points": 5000,
                        "identity_evidence": []
                    }]
                }
            }))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }
    }

    #[test]
    fn bacnet_history_import_command_is_strict_and_bounded() {
        let request = serde_json::json!({
            "device_instance": 123,
            "object_type": 20,
            "object_instance": 7,
            "first_sequence": 100,
            "count": 10
        });
        let parsed: BacnetHistoryImportCommand =
            serde_json::from_value(request.clone()).expect("valid Trend Log import request");
        assert_eq!(parsed.device_instance, 123);
        assert_eq!(parsed.object_type, 20);
        assert_eq!(parsed.object_instance, 7);
        assert_eq!(parsed.first_sequence, 100);
        assert_eq!(parsed.count, 10);
        assert_eq!(parsed.range_mode, None);
        assert!(parsed.reference_time.is_none());

        let time_request = serde_json::json!({
            "device_instance": 123,
            "object_type": 20,
            "object_instance": 7,
            "first_sequence": 100,
            "count": 10,
            "range_mode": "time",
            "reference_time": {
                "year": 2026, "month": 12, "day": 16,
                "hour": 8, "minute": 30, "second": 0, "hundredths": 0
            }
        });
        let parsed_time: BacnetHistoryImportCommand =
            serde_json::from_value(time_request).expect("valid reference-time import request");
        assert_eq!(parsed_time.range_mode.as_deref(), Some("time"));
        assert!(parsed_time
            .reference_time
            .is_some_and(BacnetHistoryReferenceTime::is_valid));
        assert!(BacnetHistoryReferenceTime {
            year: 2024,
            month: 2,
            day: 29,
            hour: 23,
            minute: 59,
            second: 59,
            hundredths: 99,
        }
        .is_valid());
        assert!(!BacnetHistoryReferenceTime {
            year: 2026,
            month: 2,
            day: 29,
            hour: 0,
            minute: 0,
            second: 0,
            hundredths: 0,
        }
        .is_valid());

        let mut extra = request;
        extra["priority"] = serde_json::json!(8);
        assert!(serde_json::from_value::<BacnetHistoryImportCommand>(extra).is_err());
    }

    #[test]
    fn bacnet_history_reference_time_uses_only_fully_specified_archived_timestamps() {
        let record = serde_json::json!({
            "timestamp": {
                "year": 2024,
                "month": 2,
                "day": 29,
                "hour": 23,
                "minute": 59,
                "second": 58,
                "hundredths": 99
            }
        });
        let reference_time = bacnet_history_reference_time_from_record(&record)
            .expect("valid archived BACnet DateTime");
        assert_eq!(
            reference_time.to_json(),
            serde_json::json!({
                "year": 2024,
                "month": 2,
                "day": 29,
                "hour": 23,
                "minute": 59,
                "second": 58,
                "hundredths": 99
            })
        );

        let wildcard = serde_json::json!({
            "timestamp": {
                "year": 2024,
                "month": 255,
                "day": 255,
                "hour": 255,
                "minute": 255,
                "second": 255,
                "hundredths": 255
            }
        });
        assert!(bacnet_history_reference_time_from_record(&wildcard).is_none());
    }

    #[test]
    fn bacnet_history_continuation_revalidates_retention_window_before_next_page() {
        // A cursor still inside the refreshed retained range may continue.
        assert_eq!(
            bacnet_history_check_continuation_window(81, 100, 20),
            BacnetHistoryContinuation::Continue
        );
        // If the ring advances and overwrites the next requested sequence,
        // abort the entire in-memory import instead of archiving a gap.
        assert_eq!(
            bacnet_history_check_continuation_window(81, 120, 20),
            BacnetHistoryContinuation::CursorExpired
        );
        // If the device has no further records, finish cleanly without
        // issuing another ReadRange page.
        assert_eq!(
            bacnet_history_check_continuation_window(101, 100, 0),
            BacnetHistoryContinuation::Complete
        );
        // Sequence rollover remains valid when the retained window wraps.
        assert_eq!(
            bacnet_history_check_continuation_window(u32::MAX, 2, 5),
            BacnetHistoryContinuation::Continue
        );
    }

    #[test]
    fn bacnet_history_pages_require_contiguous_nonzero_sequences() {
        assert!(bacnet_history_sequences_are_contiguous(&[10, 11, 12], 10));
        assert!(bacnet_history_sequences_are_contiguous(
            &[u32::MAX, 1, 2],
            u32::MAX
        ));
        assert!(bacnet_history_sequences_are_contiguous(&[], 10));
        assert!(!bacnet_history_sequences_are_contiguous(&[10, 12], 10));
        assert!(!bacnet_history_sequences_are_contiguous(&[10, 10], 10));
        assert!(!bacnet_history_sequences_are_contiguous(&[0], 1));
        assert!(!bacnet_history_sequences_are_contiguous(&[1], 0));
    }

    #[test]
    fn bacnet_history_pagination_follows_niagara_result_flags_and_sequence_wrap() {
        assert!(bacnet_history_page_requires_next(5, true, true));
        assert!(bacnet_history_page_requires_next(5, false, false));
        assert!(!bacnet_history_page_requires_next(5, false, true));
        assert!(!bacnet_history_page_requires_next(0, true, false));
        assert_eq!(bacnet_history_next_sequence(41), 42);
        assert_eq!(bacnet_history_next_sequence(u32::MAX), 1);
        // Niagara determineNextIndex(): normal retained window clamps stale
        // and future cursors to its oldest sequence.
        assert_eq!(
            bacnet_history_reconcile_next_sequence(81, Some(80), 100, 20),
            Some(81)
        );
        assert_eq!(
            bacnet_history_reconcile_next_sequence(12, Some(11), 100, 20),
            Some(81)
        );
        assert_eq!(
            bacnet_history_reconcile_next_sequence(102, Some(101), 100, 20),
            Some(81)
        );
        // Empty logs and a cursor already at Total_Record_Count are complete.
        assert_eq!(bacnet_history_reconcile_next_sequence(1, None, 0, 0), None);
        assert_eq!(
            bacnet_history_reconcile_next_sequence(101, Some(100), 100, 20),
            None
        );
        assert_eq!(
            bacnet_history_reconcile_next_sequence(101, Some(100), 100, 0),
            None
        );
        // Niagara's initial cursor is -1, not UINT32_MAX. The initial
        // expected sequence is 1, but determineNextIndex still clamps it to
        // the oldest retained sequence when the unsigned total has wrapped.
        assert_eq!(
            bacnet_history_reconcile_next_sequence(1, None, u32::MAX, 20),
            Some(u32::MAX - 19)
        );
        // Exact Niagara branches: when Record_Count exceeds Total_Record_Count,
        // do not clamp a cursor that is at/below Total_Record_Count.
        assert_eq!(
            bacnet_history_reconcile_next_sequence(1, None, 2, 5),
            Some(1)
        );
        assert_eq!(
            bacnet_history_reconcile_next_sequence(2, Some(1), 2, 5),
            Some(2)
        );
        // A cursor already processed through Total_Record_Count is complete,
        // even when the circular buffer still retains older records.
        assert_eq!(
            bacnet_history_reconcile_next_sequence(101, Some(100), 100, 20),
            None
        );
        // Circular window crossing UINT32_MAX uses Niagara's MAX_SEQ formula.
        assert_eq!(
            bacnet_history_reconcile_next_sequence(4, Some(3), 2, 5),
            Some(4_294_967_289)
        );
        let unsigned_property = serde_json::json!({
            "result": {
                "property_id": 145,
                "array_index": u32::MAX,
                "typed_value": {"value_type": "unsigned", "value": 123}
            }
        });
        assert!(matches!(
            bacnet_history_unsigned_property(&unsigned_property, 145),
            Ok(123)
        ));
        assert!(bacnet_history_unsigned_property(&unsigned_property, 141).is_err());
        let malformed_metadata = serde_json::json!({
            "result": {
                "property_id": 145,
                "array_index": u32::MAX,
                "typed_value": {"value_type": "real", "value": 123.0}
            }
        });
        assert!(bacnet_history_unsigned_property(&malformed_metadata, 145).is_err());
        let wrong_index_metadata = serde_json::json!({
            "result": {
                "property_id": 145,
                "array_index": 0,
                "typed_value": {"value_type": "unsigned", "value": 123}
            }
        });
        assert!(bacnet_history_unsigned_property(&wrong_index_metadata, 145).is_err());
        let decimal_metadata = serde_json::json!({
            "result": {
                "property_id": 145,
                "array_index": u32::MAX,
                "typed_value": {"value_type": "unsigned", "value": "4294967295",
                    "value_encoding": "decimal_string"}
            }
        });
        assert!(bacnet_history_unsigned_property(&decimal_metadata, 145).is_err());
        let ack = serde_json::json!({"first_sequence": 10, "item_count": 2});
        assert!(bacnet_history_ack_is_duplicate(Some(&ack), &ack));
        assert!(!bacnet_history_ack_is_duplicate(
            Some(&ack),
            &serde_json::json!({"first_sequence": 12, "item_count": 2})
        ));
    }

    #[test]
    fn bacnet_history_fallback_is_only_for_reject_parameter_out_of_range() {
        assert!(bacnet_history_reject_requires_reference_time_fallback(
            &serde_json::json!({
                "result": {"code": "BACNET_REJECT", "reject_reason": 6}
            })
        ));
        assert!(!bacnet_history_reject_requires_reference_time_fallback(
            &serde_json::json!({
                "result": {"code": "BACNET_REJECT", "reject_reason": 5}
            })
        ));
        assert!(!bacnet_history_reject_requires_reference_time_fallback(
            &serde_json::json!({
                "result": {"code": "BACNET_ABORT", "abort_reason": 6}
            })
        ));
    }

    #[test]
    fn bacnet_device_manager_discovery_uses_existing_supervisor_and_c_worker_path() {
        assert_eq!(
            avic_engineering_core::bacnet_manager_contract::worker_ipc_kind_for_operation(
                avic_engineering_core::bacnet_manager_contract::BacnetManagerOperation::DiscoverDevices
            ),
            Some("discover")
        );
        let (worker_id, generation, observations) =
            request_supervisor_discovery(SupervisorDiscoveryRequest {
                client: Arc::new(FakeBacnetDiscoveryHostClient),
                installation_id: "install-a".into(),
                project_id: "site-a".into(),
                station_id: "station-a".into(),
                driver_instance_id: "driver-bacnet".into(),
                probe: serde_json::json!({
                    "low_device_instance": 0,
                    "high_device_instance": 4_194_303,
                    "timeout_ms": 1_000,
                    "max_devices": 32
                }),
                request_id: "bacnet-manager-discover-001".into(),
                expected_protocol: "bacnet".into(),
            })
            .expect("BACnet discovery result from the existing Supervisor path");

        assert_eq!(worker_id, "bacnet-worker-0001");
        assert_eq!(generation, 12);
        assert_eq!(observations.len(), 1);
        assert_eq!(observations[0].protocol.0, "bacnet");
        assert_eq!(observations[0].source_driver_id, "driver-bacnet");
    }

    #[cfg(unix)]
    struct FakeBacnetHistoryImportHostClient {
        requests: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
        total_record_count: std::sync::Arc<std::sync::atomic::AtomicU64>,
    }

    #[cfg(unix)]
    impl HostControlRequestClient for FakeBacnetHistoryImportHostClient {
        fn request(&self, body: Vec<u8>, _timeout: Duration) -> io::Result<Vec<u8>> {
            let request: serde_json::Value = serde_json::from_slice(&body)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            self.requests.lock().unwrap().push(request.clone());
            let operation = request
                .get("operation")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing operation"))?;
            let payload = request
                .get("payload")
                .and_then(serde_json::Value::as_object)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing payload"))?;
            let worker_result = match operation {
                "read_bacnet_point" => {
                    let property_id = payload
                        .get("property_id")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidData, "missing property")
                        })?;
                    if property_id != 145 && property_id != 141 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "unexpected property",
                        ));
                    }
                    let total = self
                        .total_record_count
                        .load(std::sync::atomic::Ordering::SeqCst);
                    serde_json::json!({
                        "property_id": property_id,
                        "array_index": u32::MAX,
                        "typed_value": {"value_type": "unsigned", "value": total}
                    })
                }
                "read_bacnet_history" => {
                    let first_sequence = payload
                        .get("first_sequence")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidData, "missing cursor")
                        })?;
                    if first_sequence != 1 && first_sequence != 3 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "unexpected history cursor",
                        ));
                    }
                    let timestamp = |second| {
                        serde_json::json!({
                            "year": 2026, "month": 12, "day": 16, "weekday": 3,
                            "hour": 8, "minute": 0, "second": second, "hundredths": 0
                        })
                    };
                    let first = first_sequence as u32;
                    serde_json::json!({
                        "object_type": 20,
                        "object_instance": 7,
                        "first_sequence": first,
                        "item_count": 2,
                        "records": [
                            {
                                "sequence": first, "datum_tag": 0,
                                "status_flags": 0, "timestamp": timestamp(first),
                                "value": {"value_type": "real", "value": 21.5}
                            },
                            {
                                "sequence": first + 1, "datum_tag": 0,
                                "status_flags": 0, "timestamp": timestamp(first + 1),
                                "value": {"value_type": "real", "value": 21.6}
                            }
                        ],
                        "more_items": false,
                        "includes_last_item": true
                    })
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected operation",
                    ))
                }
            };
            let request_id = request
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing request_id"))?;
            serde_json::to_vec(&serde_json::json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_MUTATION_VERSION,
                "request_id": request_id,
                "ok": true,
                "result": {
                    "worker_id": "bacnet-history-worker",
                    "runtime_generation": 41,
                    "result": worker_result
                }
            }))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bacnet_history_import_api_recovers_archive_and_resumes_after_router_restart() {
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let total_record_count = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(2));
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                std::sync::Arc::new(FakeBacnetHistoryImportHostClient {
                    requests: requests.clone(),
                    total_record_count: total_record_count.clone(),
                }),
            )
            .unwrap();
        let (app, root) = fixture_router_with_protocol(supervisors, "bacnet");
        let principal = EngineeringPrincipal::new_scoped(
            "history-engineer",
            [DRIVER_CONFIGURE_SCOPE.to_owned()],
            ["host-a".to_owned()],
            ["site-a".to_owned()],
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let body = serde_json::json!({
            "device_instance": 1234,
            "object_type": 20,
            "object_instance": 7,
            "first_sequence": 1,
            "count": 10
        });
        let response = app
            .layer(Extension(principal.clone()))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-bacnet/history/read-range")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let first_status = response.status();
        let first_body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            first_status,
            StatusCode::OK,
            "History Import response: {}; Supervisor requests: {:?}",
            String::from_utf8_lossy(&first_body),
            requests
                .lock()
                .unwrap()
                .iter()
                .map(|request| request.get("operation").cloned())
                .collect::<Vec<_>>()
        );
        let first: serde_json::Value = serde_json::from_slice(&first_body).unwrap();
        assert_eq!(first["archive"]["appended_records"], 2);
        assert_eq!(first["archive"]["total_records"], 2);
        assert_eq!(first["archive"]["runtime_generation"], 41);
        assert_eq!(first["history_import"]["pages_read"], 1);
        assert_eq!(first["history_import"]["next_first_sequence"], 3);

        // Simulate the remote TrendLog advancing while the Station is offline.
        // The restarted importer must continue at sequence 3, not replay 1..2.
        total_record_count.store(4, std::sync::atomic::Ordering::SeqCst);

        // Recreate the API composition root and reopen the same durable store.
        // This exercises archive recovery rather than reusing the first handle.
        let registry = standard_logic_block_registry().unwrap();
        let store = TransactionalEngineeringStore::open(root.path()).unwrap();
        let restarted_supervisors = SupervisorWorkerRegistry::new();
        restarted_supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                std::sync::Arc::new(FakeBacnetHistoryImportHostClient {
                    requests: requests.clone(),
                    total_record_count: total_record_count.clone(),
                }),
            )
            .unwrap();
        let restarted = router_with_transactional_store_and_supervisor_registry(
            store,
            registry,
            RuntimeStationRegistry::new(),
            restarted_supervisors,
        );
        let response = restarted
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-bacnet/history/read-range")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let resumed: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(resumed["archive"]["appended_records"], 2);
        assert_eq!(resumed["archive"]["total_records"], 4);
        assert_eq!(resumed["history_import"]["next_first_sequence"], 5);
        let history_cursors = requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| {
                request.get("operation").and_then(serde_json::Value::as_str)
                    == Some("read_bacnet_history")
            })
            .filter_map(|request| request.get("payload")?.get("first_sequence")?.as_u64())
            .collect::<Vec<_>>();
        assert_eq!(
            history_cursors,
            vec![1, 3],
            "restart must resume at the next durable sequence without replay"
        );
    }

    #[cfg(unix)]
    struct FakeBacnetTimeHistoryHostClient {
        requests: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    }

    #[cfg(unix)]
    impl HostControlRequestClient for FakeBacnetTimeHistoryHostClient {
        fn request(&self, body: Vec<u8>, _timeout: Duration) -> io::Result<Vec<u8>> {
            let request: serde_json::Value = serde_json::from_slice(&body)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            let request_id = request
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing request_id"))?;
            if request.get("operation").and_then(serde_json::Value::as_str)
                != Some("read_bacnet_history")
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "time-range import must not request sequence metadata",
                ));
            }
            let payload = request
                .get("payload")
                .and_then(serde_json::Value::as_object)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing payload"))?;
            if payload
                .get("range_mode")
                .and_then(serde_json::Value::as_str)
                != Some("time")
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "expected RR_BY_TIME",
                ));
            }

            let mut requests = self.requests.lock().unwrap();
            requests.push(request.clone());
            let page = requests.len();
            let (first_sequence, first_second, more_items, includes_last_item) = match page {
                1 => (10u32, 10u32, true, false),
                2 => (12u32, 12u32, false, true),
                3 => (14u32, 14u32, false, true),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected extra history page",
                    ))
                }
            };
            drop(requests);

            let timestamp = |second| {
                serde_json::json!({
                    "year": 2026, "month": 12, "day": 16, "weekday": 3,
                    "hour": 8, "minute": 0, "second": second, "hundredths": 0
                })
            };
            let records = (0..2u32)
                .map(|offset| {
                    let sequence = first_sequence + offset;
                    serde_json::json!({
                        "sequence": sequence,
                        "datum_tag": 0,
                        "status_flags": 0,
                        "timestamp": timestamp(first_second + offset),
                        "value": {"value_type": "real", "value": 20.0 + f64::from(sequence) / 100.0}
                    })
                })
                .collect::<Vec<_>>();
            let worker_result = serde_json::json!({
                "object_type": 20,
                "object_instance": 7,
                "first_sequence": first_sequence,
                "item_count": records.len(),
                "records": records,
                "more_items": more_items,
                "includes_last_item": includes_last_item
            });
            serde_json::to_vec(&serde_json::json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_MUTATION_VERSION,
                "request_id": request_id,
                "ok": true,
                "result": {
                    "worker_id": "bacnet-history-worker",
                    "runtime_generation": 41,
                    "result": worker_result
                }
            }))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bacnet_history_import_continues_multiple_rr_by_time_pages() {
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                std::sync::Arc::new(FakeBacnetTimeHistoryHostClient {
                    requests: requests.clone(),
                }),
            )
            .unwrap();
        let (app, root) = fixture_router_with_protocol(supervisors, "bacnet");
        let principal = EngineeringPrincipal::new_scoped(
            "history-engineer",
            [DRIVER_CONFIGURE_SCOPE.to_owned()],
            ["host-a".to_owned()],
            ["site-a".to_owned()],
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let initial_reference_time = serde_json::json!({
            "year": 2026, "month": 12, "day": 16,
            "hour": 8, "minute": 0, "second": 0, "hundredths": 0
        });
        let body = serde_json::json!({
            "device_instance": 1234,
            "object_type": 20,
            "object_instance": 7,
            "first_sequence": 1,
            "count": 2,
            "range_mode": "time",
            "reference_time": initial_reference_time
        });
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-bacnet/history/read-range")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let payload = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "RR_BY_TIME import response: {}",
            String::from_utf8_lossy(&payload)
        );
        let result: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(result["history_import"]["active_range_mode"], "time");
        assert_eq!(result["history_import"]["pages_read"], 2);
        assert_eq!(result["history_import"]["has_more_pages"], false);
        assert_eq!(result["history_import"]["next_first_sequence"], 14);
        assert_eq!(
            result["history_import"]["next_reference_time"],
            serde_json::json!({
                "year": 2026, "month": 12, "day": 16,
                "hour": 8, "minute": 0, "second": 13, "hundredths": 0
            })
        );
        assert_eq!(result["archive"]["appended_records"], 4);
        assert_eq!(result["archive"]["total_records"], 4);

        {
            let requests = requests.lock().unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(
                requests[0]["payload"]["first_sequence"], 1,
                "first RR_BY_TIME request keeps the caller's initial cursor"
            );
            assert_eq!(
                requests[0]["payload"]["reference_time"],
                initial_reference_time
            );
            assert_eq!(requests[1]["payload"]["first_sequence"], 12);
            assert_eq!(
                requests[1]["payload"]["reference_time"],
                serde_json::json!({
                    "year": 2026, "month": 12, "day": 16,
                    "hour": 8, "minute": 0, "second": 11, "hundredths": 0
                }),
                "continuation must anchor to the last timestamp returned by page one"
            );
        }

        // Recreate the API router and archive handle. With no caller-supplied
        // reference time, RR_BY_TIME must resume from the durable last record.
        let registry = standard_logic_block_registry().unwrap();
        let store = TransactionalEngineeringStore::open(root.path()).unwrap();
        let restarted_supervisors = SupervisorWorkerRegistry::new();
        restarted_supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                std::sync::Arc::new(FakeBacnetTimeHistoryHostClient {
                    requests: requests.clone(),
                }),
            )
            .unwrap();
        let restarted = router_with_transactional_store_and_supervisor_registry(
            store,
            registry,
            RuntimeStationRegistry::new(),
            restarted_supervisors,
        );
        let resumed_body = serde_json::json!({
            "device_instance": 1234,
            "object_type": 20,
            "object_instance": 7,
            "first_sequence": 1,
            "count": 2,
            "range_mode": "time"
        });
        let response = restarted
            .layer(Extension(EngineeringPrincipal::new_scoped(
                "history-engineer",
                [DRIVER_CONFIGURE_SCOPE.to_owned()],
                ["host-a".to_owned()],
                ["site-a".to_owned()],
                [("site-a".to_owned(), "station-a".to_owned())],
            )))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-bacnet/history/read-range")
                    .header("content-type", "application/json")
                    .body(Body::from(resumed_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let resumed_status = response.status();
        let resumed_payload = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            resumed_status,
            StatusCode::OK,
            "RR_BY_TIME resumed import response: {}",
            String::from_utf8_lossy(&resumed_payload)
        );
        let resumed: serde_json::Value = serde_json::from_slice(&resumed_payload).unwrap();
        assert_eq!(resumed["history_import"]["pages_read"], 1);
        assert_eq!(resumed["history_import"]["next_first_sequence"], 16);
        assert_eq!(resumed["archive"]["appended_records"], 2);
        assert_eq!(resumed["archive"]["total_records"], 6);
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[2]["payload"]["first_sequence"], 14);
        assert_eq!(
            requests[2]["payload"]["reference_time"],
            serde_json::json!({
                "year": 2026, "month": 12, "day": 16,
                "hour": 8, "minute": 0, "second": 13, "hundredths": 0
            }),
            "restart must resume from the archive's last timestamp"
        );
    }

    fn authorized(router: Router) -> Router {
        let principal = EngineeringPrincipal::new(
            "test-engineer",
            [TREE_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        router.layer(Extension(principal))
    }

    #[tokio::test]
    async fn discovery_inbox_requires_driver_configure_scope() {
        let (app, _root) = fixture_router();
        let principal = EngineeringPrincipal::new(
            "tree-reader",
            [TREE_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-modbus/discovery/inbox")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::json!({
                        "transaction_id": "http-discovery-unauthorized",
                        "probe": {
                            "protocol": "modbus-tcp",
                            "function": 3,
                            "address": 0,
                            "count": 2
                        }
                    }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn discovery_inbox_rejects_requests_without_trusted_identity() {
        let (app, _root) = fixture_router();
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-modbus/discovery/inbox")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn discovery_inbox_rejects_unknown_driver_route_scope() {
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                std::sync::Arc::new(FakeDiscoveryHostClient),
            )
            .unwrap();
        let (app, _root) = fixture_router_with_supervisors(supervisors);
        let principal = EngineeringPrincipal::new_scoped(
            "driver-engineer",
            [DRIVER_CONFIGURE_SCOPE.to_owned()],
            ["host-a".to_owned()],
            ["site-a".to_owned()],
            Vec::<(String, String)>::new(),
        );
        let body = serde_json::json!({
            "transaction_id": "http-discovery-scope-mismatch",
            "probe": {
                "protocol": "modbus-tcp",
                "function": 3,
                "address": 0,
                "count": 2
            }
        });
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-other/discovery/inbox")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn discovery_inbox_accepts_only_active_worker_observations_and_persists_them() {
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                std::sync::Arc::new(FakeDiscoveryHostClient),
            )
            .unwrap();
        let (app, _root) = fixture_router_with_supervisors(supervisors);
        let principal = EngineeringPrincipal::new_scoped(
            "driver-engineer",
            [
                TREE_READ_SCOPE.to_owned(),
                DRIVER_CONFIGURE_SCOPE.to_owned(),
            ],
            ["host-a".to_owned()],
            ["site-a".to_owned()],
            Vec::<(String, String)>::new(),
        );
        let body = serde_json::json!({
            "transaction_id": "http-discovery-generation-2",
            "probe": {
                "protocol": "modbus-tcp",
                "function": 3,
                "address": 0,
                "count": 2
            }
        });
        let response = app
            .clone()
            .layer(Extension(principal.clone()))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-modbus/discovery/inbox")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let payload = to_bytes(response.into_body(), 4096).await.unwrap();
        let accepted: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(accepted["accepted"], 1);
        assert_eq!(accepted["persisted"], true);
        assert_eq!(accepted["runtime_generation"], 9);
        assert_eq!(accepted["generation"], "http-discovery-generation-2");
        assert_eq!(accepted["application_revision"], 1);
        assert_eq!(accepted["document_revision"], 2);
        assert_eq!(accepted["station_revision"], 2);
        assert_eq!(
            accepted["observation_ids"],
            serde_json::json!(["http-modbus-observation-1"])
        );

        let tree_response = app
            .clone()
            .layer(Extension(principal.clone()))
            .oneshot(
                HttpRequest::builder()
                    .method("GET")
                    .uri("/api/v1/projects/site-a/tree/children?parent_id=application%2Fscada-app%2Fstation%2Fstation-a%2Fdiscovery-inbox")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tree_response.status(), StatusCode::OK);
        let tree_payload = to_bytes(tree_response.into_body(), 8192).await.unwrap();
        let tree_text = String::from_utf8(tree_payload.to_vec()).unwrap();
        assert!(tree_text.contains("127.0.0.1:15020/unit/8"));

        let accept_body = serde_json::json!({
            "transaction_id": "http-match-add-generation-3",
            "device_id": "device-modbus-unit-8",
            "device_name": "Modbus Device Unit 8",
            "expected_generation": "http-discovery-generation-2",
            "expected_application_revision": 1,
            "expected_document_revision": 2,
            "expected_station_revision": 2
        });
        let accept_response = app
            .clone()
            .layer(Extension(principal.clone()))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/networks/network-modbus/drivers/driver-modbus/discovery/http-modbus-observation-1/accept")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&accept_body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(accept_response.status(), StatusCode::OK);
        let accept_payload = to_bytes(accept_response.into_body(), 4096).await.unwrap();
        let added: serde_json::Value = serde_json::from_slice(&accept_payload).unwrap();
        assert_eq!(added["accepted"], true);
        assert_eq!(added["device_id"], "device-modbus-unit-8");
        assert_eq!(added["identity_verified"], false);
        assert_eq!(added["generation"], "http-match-add-generation-3");

        let driver_response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .method("GET")
                    .uri("/api/v1/projects/site-a/tree/children?parent_id=application%2Fscada-app%2Fstation%2Fstation-a%2Fnetworks%2Fnetwork%2Fnetwork-modbus%2Fdriver%2Fdriver-modbus")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(driver_response.status(), StatusCode::OK);
        let driver_payload = to_bytes(driver_response.into_body(), 8192).await.unwrap();
        let driver_text = String::from_utf8(driver_payload.to_vec()).unwrap();
        assert!(driver_text.contains("Modbus Device Unit 8"));
        assert!(driver_text.contains("\"device_origin\":\"simulator\""));
    }

    #[tokio::test]
    async fn supervisor_inventory_is_project_scoped_and_uses_the_host_control_owner() {
        let runtime = avic_system_runtime::host_control_runtime::HostControlRuntime::start(|| {
            Ok(avic_system_runtime::WorkerSupervisor::new())
        })
        .unwrap();
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".to_owned(),
                    application_id: "scada-app".to_owned(),
                    station_id: "station-a".to_owned(),
                },
                "install-a",
                Arc::new(runtime.client()),
            )
            .unwrap();
        let (app, _root) = fixture_router_with_supervisors(supervisors);
        let principal = EngineeringPrincipal::new_scoped(
            "supervisor-viewer",
            [DRIVER_READ_SCOPE.to_owned()],
            ["install-a".to_owned()],
            ["site-a".to_owned()],
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/supervisor/workers")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let snapshot: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(snapshot["runtime_state"], "empty");
        assert_eq!(snapshot["workers"], serde_json::json!([]));
        runtime.shutdown().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn supervisor_inventory_flows_through_authenticated_uds_to_workbench_api() {
        use avic_system_runtime::{
            host_control_runtime::HostControlRuntime,
            host_control_uds::{
                UdsHostControlClient, UdsHostControlConfig, UdsHostControlServer,
                UdsPeerCredentials,
            },
        };
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::thread;

        let runtime_directory = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            runtime_directory.path(),
            std::fs::Permissions::from_mode(0o710),
        )
        .unwrap();
        let host_uid = unsafe { libc::geteuid() };
        let host_gid = unsafe { libc::getegid() };
        let server = UdsHostControlServer::bind(UdsHostControlConfig {
            socket_path: runtime_directory.path().join("runtime-host.sock"),
            host_uid,
            allowed_peers: vec![UdsPeerCredentials {
                uid: host_uid,
                gid: host_gid,
            }],
            connection_workers: 2,
            request_timeout: Duration::from_secs(2),
        })
        .unwrap();
        let runtime =
            HostControlRuntime::start(|| Ok(avic_system_runtime::WorkerSupervisor::new())).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let host_control_client = runtime.client();
        let join = thread::spawn(move || server.run(host_control_client, server_shutdown).unwrap());

        let remote = Arc::new(
            UdsHostControlClient::new(
                runtime_directory.path().join("runtime-host.sock"),
                UdsPeerCredentials {
                    uid: host_uid,
                    gid: host_gid,
                },
            )
            .unwrap(),
        );
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".to_owned(),
                    application_id: "scada-app".to_owned(),
                    station_id: "station-a".to_owned(),
                },
                "install-a",
                remote,
            )
            .unwrap();
        let (app, _root) = fixture_router_with_supervisors(supervisors);
        let principal = EngineeringPrincipal::new_scoped(
            "supervisor-viewer",
            [DRIVER_READ_SCOPE.to_owned()],
            ["install-a".to_owned()],
            ["site-a".to_owned()],
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri(
                        "/api/v1/projects/site-a/applications/scada-app/stations/station-a/supervisor/workers",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let snapshot: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(snapshot["runtime_state"], "empty");
        assert_eq!(snapshot["workers"], serde_json::json!([]));

        shutdown.store(true, Ordering::Release);
        join.join().unwrap();
        runtime.shutdown().unwrap();
    }

    #[tokio::test]
    async fn supervisor_inventory_requires_installation_grant() {
        let runtime = avic_system_runtime::host_control_runtime::HostControlRuntime::start(|| {
            Ok(avic_system_runtime::WorkerSupervisor::new())
        })
        .unwrap();
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".to_owned(),
                    application_id: "scada-app".to_owned(),
                    station_id: "station-a".to_owned(),
                },
                "install-a",
                std::sync::Arc::new(runtime.client()),
            )
            .unwrap();
        let (app, _root) = fixture_router_with_supervisors(supervisors);
        let principal = EngineeringPrincipal::new(
            "wrong-installation",
            [DRIVER_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/supervisor/workers")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        runtime.shutdown().unwrap();
    }

    #[tokio::test]
    async fn supervisor_inventory_requires_driver_read_scope() {
        let (app, _root) = fixture_router();
        let principal = EngineeringPrincipal::new(
            "tree-only",
            [TREE_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
            .layer(Extension(principal))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/supervisor/workers")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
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
    async fn authenticated_engineer_can_read_persisted_modbus_simulator_point_under_device() {
        let (app, _root) = fixture_router();
        let response = authorized(app)
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/tree/children?parent_id=application%2Fscada-app%2Fstation%2Fstation-a%2Fnetworks%2Fnetwork%2Fnetwork-modbus%2Fdriver%2Fdriver-modbus%2Fdevice%2Fdevice-simulator")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let page: TreePage = serde_json::from_slice(&body).unwrap();
        assert!(page.nodes.iter().any(|node| {
            node.kind == avic_engineering_core::tree_api::TreeNodeKind::Point
                && node.node_id == "point/scada-app/station-a/modbus.holding.40001"
                && node.display_name == "Supply Air Temperature"
        }));
    }

    #[tokio::test]
    async fn authenticated_identity_without_tree_scope_is_forbidden() {
        let principal =
            EngineeringPrincipal::new("viewer", ["profile.read".to_owned()], ["site-a".to_owned()]);
        let (app, _root) = fixture_router();
        let response = app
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

    #[test]
    fn security_core_station_grants_are_preserved_without_project_expansion() {
        let security_principal = avic_security_core::rbac::Principal::from_roles_and_grants(
            "station-operator",
            Vec::<String>::new(),
            [avic_security_core::rbac::Grant {
                permission_id: "point.read".to_owned(),
                installation_id: None,
                project_id: Some("site-a".to_owned()),
                station_id: Some("station-a".to_owned()),
            }],
        )
        .unwrap();
        let principal =
            EngineeringPrincipal::from_security_principal("station-operator", &security_principal);
        assert!(!principal.scopes.contains(TREE_READ_SCOPE));
        assert!(principal.scopes.contains(RUNTIME_READ_SCOPE));
        assert!(!principal.can_read_project("site-a"));
        assert!(principal.can_read_station("site-a", "station-a"));
        assert!(!principal.can_read_station("site-a", "station-b"));
        assert!(!principal.can_read_station("site-b", "station-a"));
    }

    #[test]
    fn persisted_station_point_write_grant_does_not_expand_to_neighbor_station() {
        use avic_security_core::identity_store::{
            IdentityStore, RoleAssignment, RoleAssignmentScope,
        };

        let directory = tempfile::tempdir().unwrap();
        let store = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        store
            .bootstrap_first_system_administrator(
                "admin-1",
                "admin.one",
                "Administrator",
                "CorrectHorseBattery9",
                "install-A",
                "2026-12-23T00:00:00Z",
            )
            .unwrap();
        store
            .create_user(
                "engineer-1",
                "engineer.one",
                "Engineer One",
                "CorrectHorseBattery9",
                "2026-12-23T00:00:00Z",
            )
            .unwrap();
        let admin = store.principal_for_user("admin-1").unwrap();

        store
            .assign_role_authorized(
                &admin,
                RoleAssignment {
                    assignment_id: "project-viewer".into(),
                    user_id: "engineer-1".into(),
                    role_id: "viewer".into(),
                    scope: RoleAssignmentScope::Project,
                    installation_id: Some("install-A".into()),
                    project_id: Some("project-A".into()),
                    station_id: None,
                    assigned_by: "admin-1".into(),
                    assigned_at: "2026-12-23T00:00:00Z".into(),
                },
            )
            .unwrap();
        store
            .assign_role_authorized(
                &admin,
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
        let audit = avic_security_core::audit::AuditChain::open(
            directory.path().join("identity-audit.jsonl"),
        )
        .unwrap();
        store.flush_audit_outbox(&audit).unwrap();

        let persisted = store.principal_for_user("engineer-1").unwrap();
        let token = "a".repeat(64);
        let principal = EngineeringPrincipal::from_authenticated_session(token.clone(), persisted)
            .expect("trusted Core session token");
        assert_eq!(principal.session_token.as_deref(), Some(token.as_str()));
        assert!(
            !format!("{principal:?}").contains(&token),
            "Debug must redact bearer token"
        );
        assert!(principal.can_write_point_at("install-A", "project-A", "station-A"));
        assert!(
            !principal.can_read_installation("install-A"),
            "scoped principals do not populate the legacy installation cache"
        );
        assert!(
            bacnet_lease_session(&principal, "install-A", "project-A", "station-A").is_ok(),
            "lease authorization must use the exact persisted Station grant"
        );
        assert!(matches!(
            bacnet_lease_session(&principal, "install-A", "project-A", "station-B"),
            Err(ApiError::Forbidden)
        ));
        assert!(!principal.can_write_point_at("install-A", "project-A", "station-B"));
        assert!(!principal.can_write_point_at("install-B", "project-A", "station-A"));
    }

    #[test]
    fn security_core_point_write_permission_maps_to_explicit_point_write_scope() {
        let security_principal = avic_security_core::rbac::Principal::from_roles_and_grants(
            "station-operator",
            Vec::<String>::new(),
            [avic_security_core::rbac::Grant {
                permission_id: "point.write".to_owned(),
                installation_id: None,
                project_id: Some("site-a".to_owned()),
                station_id: Some("station-a".to_owned()),
            }],
        )
        .unwrap();
        let principal =
            EngineeringPrincipal::from_security_principal("station-operator", &security_principal);
        assert!(principal.scopes.contains(POINT_WRITE_SCOPE));
        assert!(!principal.scopes.contains(DRIVER_CONFIGURE_SCOPE));
        assert!(!principal.scopes.contains(TREE_READ_SCOPE));
        assert!(!principal.can_read_project("site-a"));
        assert!(principal.can_read_station("site-a", "station-a"));
        assert!(!principal.can_read_station("site-a", "station-b"));
    }

    #[tokio::test]
    async fn station_only_grant_cannot_browse_project_tree() {
        let (app, _root) = fixture_router();
        let principal = EngineeringPrincipal::new_scoped(
            "station-operator",
            [TREE_READ_SCOPE.to_owned()],
            Vec::<String>::new(),
            Vec::<String>::new(),
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let response = app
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
    async fn driver_interface_requires_its_explicit_read_scope() {
        let (app, _root) = fixture_router();
        let principal = EngineeringPrincipal::new(
            "engineer-a",
            [TREE_READ_SCOPE.to_owned()],
            ["site-a".to_owned()],
        );
        let response = app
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
                "runtime-overlay-generation-1",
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
                                bacnet_proxy: None,
                            }],
                            interlocks: vec![],
                            bacnet_schedules: vec![],
                            bacnet_calendars: vec![],
                            bacnet_notification_classes: vec![],
                            bacnet_event_enrollments: vec![],
                            bacnet_trend_logs: vec![],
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
        let principal = EngineeringPrincipal::new_scoped(
            "test-engineer",
            [RUNTIME_READ_SCOPE.to_owned()],
            Vec::<String>::new(),
            Vec::<String>::new(),
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let response = app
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

        // A station-only grant cannot read a neighboring station in the same project.
        let neighbor_response = router_with_runtime_registry(tree.clone(), runtimes.clone())
            .layer(Extension(EngineeringPrincipal::new_scoped(
                "station-operator",
                [RUNTIME_READ_SCOPE.to_owned()],
                Vec::<String>::new(),
                Vec::<String>::new(),
                [("site-a".to_owned(), "station-a".to_owned())],
            )))
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-b/runtime/points")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(neighbor_response.status(), StatusCode::FORBIDDEN);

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

    #[test]
    fn bacnet_learn_page_retries_same_cursor_until_page_fits() {
        let mut requested_cursors = Vec::new();
        let request_offset = 80u64;
        let (page, successful_limit) = request_bacnet_learn_page_with_backoff_from(
            request_offset,
            INITIAL_LEARN_PAGE_SIZE,
            |offset, limit| {
                requested_cursors.push((offset, limit));
                if limit > 5 {
                    Err(ApiError::LearnPageTooLarge)
                } else {
                    Ok(serde_json::json!({
                        "offset": request_offset,
                        "next_offset": request_offset + limit,
                        "limit": limit
                    }))
                }
            },
        )
        .expect("smaller Learn page should fit");

        assert_eq!(
            requested_cursors,
            vec![(80, 40), (80, 20), (80, 10), (80, 5)]
        );
        assert_eq!(successful_limit, 5);
        assert_eq!(page["offset"], 80);
        assert_eq!(page["next_offset"], 85);
    }

    #[test]
    fn bacnet_learn_page_does_not_retry_other_errors_or_after_single_object() {
        let mut attempts = Vec::new();
        let result =
            request_bacnet_learn_page_with_backoff_from(0, INITIAL_LEARN_PAGE_SIZE, |_, limit| {
                attempts.push(limit);
                Err(ApiError::Unavailable)
            });
        assert!(matches!(result, Err(ApiError::Unavailable)));
        assert_eq!(attempts, vec![40]);

        let mut attempts = Vec::new();
        let result =
            request_bacnet_learn_page_with_backoff_from(0, INITIAL_LEARN_PAGE_SIZE, |_, limit| {
                attempts.push(limit);
                Err(ApiError::LearnPageTooLarge)
            });
        assert!(matches!(result, Err(ApiError::Unavailable)));
        assert_eq!(attempts, vec![40, 20, 10, 5, 1]);
    }

    #[test]
    fn bacnet_learn_page_backoff_starts_with_previous_successful_limit() {
        let mut requested = Vec::new();
        let (_, successful_limit) =
            request_bacnet_learn_page_with_backoff_from(40, 20, |offset, limit| {
                requested.push((offset, limit));
                if limit > 10 {
                    Err(ApiError::LearnPageTooLarge)
                } else {
                    Ok(serde_json::json!({"offset": offset, "limit": limit}))
                }
            })
            .expect("the page should fit after one backoff");
        assert_eq!(requested, vec![(40, 20), (40, 10)]);
        assert_eq!(successful_limit, 10);
    }

    #[test]
    fn bacnet_learn_page_metadata_allows_mixed_page_strategies_only() {
        let mut aggregate = serde_json::json!({
            "read_property_multiple_supported": true,
            "segmentation_transmit_supported": false,
            "remote_max_apdu": 1476,
            "local_max_apdu": 1476,
            "negotiated_max_apdu": 1476,
            "rpm_initial_group_size": 8,
            "rpm_plan_mode": "rpm_single_unsegmented",
            "object_name_strategy": "rpm_single_unsegmented",
            "learn_properties_strategy": "rpm_apdu_groups"
        });
        let page = serde_json::json!({
            "read_property_multiple_supported": true,
            "segmentation_transmit_supported": false,
            "remote_max_apdu": 1476,
            "local_max_apdu": 1476,
            "negotiated_max_apdu": 1476,
            "rpm_initial_group_size": 8,
            "rpm_plan_mode": "rpm_apdu_groups",
            "object_name_strategy": "rpm_apdu_groups",
            "learn_properties_strategy": "rpm_single_unsegmented"
        });
        merge_bacnet_learn_page_metadata(&mut aggregate, &page)
            .expect("page-local strategy changes must not abort Learn");
        assert_eq!(aggregate["rpm_plan_mode"], "mixed");
        assert_eq!(aggregate["object_name_strategy"], "mixed");
        assert_eq!(aggregate["learn_properties_strategy"], "mixed");

        // Group sizing is also selected for each page, not a device
        // capability. A changed size must be reported as mixed.
        let mut different_group_size = page.clone();
        different_group_size["rpm_initial_group_size"] = serde_json::json!(4);
        merge_bacnet_learn_page_metadata(&mut aggregate, &different_group_size)
            .expect("page-local RPM group sizing must not abort Learn");
        assert_eq!(aggregate["rpm_initial_group_size"], "mixed");

        // Once a field is mixed, subsequent pages must not restore the
        // first page's value.
        // Reproduce the simulator sequence observed in production:
        // rpm_single_unsegmented -> rpm_apdu_groups -> rpm_single_unsegmented.
        // The third page must not reset any aggregate field to page one's
        // strategy after the aggregate has already become mixed.
        let mut third_page = page.clone();
        third_page["rpm_initial_group_size"] = serde_json::json!(16);
        third_page["rpm_plan_mode"] = serde_json::json!("segmented_single_then_grouped");
        third_page["object_name_strategy"] = serde_json::json!("rpm_single_unsegmented");
        third_page["learn_properties_strategy"] =
            serde_json::json!("rpm_groups_with_individual_fallback");
        merge_bacnet_learn_page_metadata(&mut aggregate, &third_page)
            .expect("the short final page may return to the first page's strategy");
        assert_eq!(aggregate["rpm_initial_group_size"], "mixed");
        assert_eq!(aggregate["rpm_plan_mode"], "mixed");
        assert_eq!(aggregate["object_name_strategy"], "mixed");
        assert_eq!(aggregate["learn_properties_strategy"], "mixed");

        let mut incompatible = page.clone();
        incompatible["remote_max_apdu"] = serde_json::json!(480);
        assert!(matches!(
            merge_bacnet_learn_page_metadata(&mut aggregate, &incompatible),
            Err(ApiError::Unavailable)
        ));
    }

    #[test]
    fn bacnet_learn_page_backoff_is_bounded_and_monotonic() {
        let mut size = 40;
        let mut sequence = vec![size];
        while let Some(next) = next_bacnet_learn_page_size(size) {
            assert!(next < size);
            size = next;
            sequence.push(size);
        }
        assert_eq!(sequence, vec![40, 20, 10, 5, 1]);
        assert_eq!(next_bacnet_learn_page_size(1), None);
        assert_eq!(next_bacnet_learn_page_size(7), None);
    }

    #[test]
    fn bacnet_point_import_collects_all_learn_pages_with_stable_worker_generation() {
        let mut requested = Vec::new();
        let objects = collect_bacnet_learn_objects(123, |offset, limit| {
            requested.push((offset, limit));
            if limit > 20 {
                return Err(ApiError::LearnPageTooLarge);
            }
            let total = 120u64;
            let count = limit.min(total - offset);
            let page_objects = (0..count)
                .map(|index| {
                    let object_index = offset + index + 1;
                    serde_json::json!({
                        "object_type": 0,
                        "object_instance": object_index,
                        "array_index": object_index
                    })
                })
                .collect::<Vec<_>>();
            Ok(serde_json::json!({
                "worker_id": "bacnet-worker-1",
                "runtime_generation": 7,
                "result": {
                    "complete": true,
                    "device_instance": 123,
                    "offset": offset,
                    "object_count": total,
                    "page_count": count,
                    "has_more": offset + count < total,
                    "next_offset": offset + count,
                    "objects": page_objects
                }
            }))
        })
        .expect("all 120 Object_List entries should be collected");

        assert_eq!(objects.len(), 120);
        assert_eq!(objects[0]["array_index"], 1);
        assert_eq!(objects[119]["array_index"], 120);
        assert_eq!(
            requested,
            vec![
                (0, 40),
                (0, 20),
                (20, 20),
                (40, 20),
                (60, 20),
                (80, 20),
                (100, 20),
            ]
        );
    }

    #[test]
    fn bacnet_learn_accepts_an_empty_object_list() {
        let objects = collect_bacnet_learn_objects(123, |offset, limit| {
            assert_eq!((offset, limit), (0, 40));
            Ok(serde_json::json!({
                "worker_id": "bacnet-worker-empty",
                "runtime_generation": 7,
                "result": {
                    "complete": true,
                    "device_instance": 123,
                    "offset": 0,
                    "object_count": 0,
                    "page_count": 0,
                    "has_more": false,
                    "next_offset": 0,
                    "objects": []
                }
            }))
        })
        .expect("an empty Niagara Object_List is a complete Learn result");
        assert!(objects.is_empty());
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

#[cfg(all(test, unix))]
mod real_http_e2e {
    use super::tests::fixture_router_with_protocol_for_e2e;
    use super::*;
    use avic_system_runtime::driver_instance::DriverInstanceDescriptor;
    use avic_system_runtime::host_control::{
        HOST_CONTROL_CONTRACT, HOST_CONTROL_MUTATION_VERSION, MAX_HOST_CONTROL_RESPONSE_BYTES,
    };
    use avic_system_runtime::ipc::IpcEnvelope;
    use avic_system_runtime::worker_registry::WorkerRegistry;
    use avic_system_runtime::{WorkerState, WorkerSupervisor};
    use axum::body::{to_bytes, Body};
    use axum::http::{Request as HttpRequest, StatusCode};
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::io;
    use std::net::UdpSocket;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::Mutex;
    use std::thread;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;
    use tower::ServiceExt;

    const DEVICE_INSTANCE: u64 = 123;

    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    struct PrivateStateDir {
        _dir: TempDir,
        worker_root: PathBuf,
    }

    impl Drop for PrivateStateDir {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.worker_root, fs::Permissions::from_mode(0o700));
        }
    }

    fn wait_until_running(supervisor: &mut WorkerSupervisor, worker_id: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let events = supervisor.watchdog_tick();
            if let Some(event) = events.iter().find(|event| {
                event.worker_id == worker_id
                    && matches!(
                        event.action,
                        avic_system_runtime::WatchdogAction::Fault
                            | avic_system_runtime::WatchdogAction::RestartLimitReached
                    )
            }) {
                panic!(
                    "Supervisor rejected BACnet Worker startup: {:?}",
                    event.detail
                );
            }
            let status = supervisor.status(worker_id).expect("Worker status");
            match status.state {
                WorkerState::Running => return,
                WorkerState::Exited
                | WorkerState::Quarantined
                | WorkerState::RestartLimitReached
                | WorkerState::Stopped => {
                    panic!("BACnet Worker failed startup: {status:?}");
                }
                WorkerState::Starting | WorkerState::Ready | WorkerState::Backoff => {}
            }
            assert!(
                Instant::now() < deadline,
                "Worker startup timed out: {status:?}"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn start_real_worker(
        worker_path: PathBuf,
        simulator_path: PathBuf,
        interface_name: &str,
    ) -> (WorkerSupervisor, String, ChildGuard, PrivateStateDir) {
        // The worker deliberately uses an ephemeral unicast port because the
        // simulator already owns BACnet/IP port 47808 on this test host. BACnet
        // broadcasts still target the worker's actual receive port; otherwise
        // I-Have is sent to 47808 and can never reach the worker.
        let port_guard = UdpSocket::bind(("127.0.0.1", 0)).expect("reserve BACnet client port");
        let local_port = port_guard.local_addr().unwrap().port();

        let simulator = ChildGuard(
            Command::new(simulator_path)
                .arg(DEVICE_INSTANCE.to_string())
                .env("BACNET_IFACE", interface_name)
                .env("BACNET_IP_PORT", "47808")
                .env("BACNET_IP_BROADCAST_PORT", local_port.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start pinned BACnet/IP simulator"),
        );

        let state_dir = tempfile::tempdir().expect("private worker state directory");
        let worker_root = state_dir.path().join("workers");
        fs::create_dir_all(&worker_root).unwrap();
        set_mode(state_dir.path(), 0o700);
        let worker_name = "avic-bacnet-c-worker";
        let trusted_executable = worker_root.join(worker_name);
        fs::copy(&worker_path, &trusted_executable).expect("copy C Worker into trusted root");
        set_mode(&trusted_executable, 0o500);
        set_mode(&worker_root, 0o500);
        let executable_sha256 = format!(
            "{:x}",
            Sha256::digest(fs::read(&trusted_executable).expect("read C Worker"))
        );

        drop(port_guard);
        let registry_document = json!({
            "contract": "avic.runtime.worker-registry",
            "version": 2,
            "worker_root": "workers",
            "workers": [{
                "id": "bacnet-ip-template",
                "runtime_profile": "native_c",
                "executable": worker_name,
                "executable_sha256": executable_sha256,
                "args": [],
                "autostart": false,
                "critical": false,
                "worker_config": {
                    "protocol": "bacnet-ip", "host": "127.0.0.1",
                    "port": 47808, "local_port": local_port, "network_number": 1,
                    "device_instance": 4194303, "timeout_ms": 10000
                },
                "scope": {
                    "installation_id": "template-install", "project_id": "template-project",
                    "station_id": "template-station", "driver_instance_id": "template-driver",
                    "worker_id": "a1111111-b222-4333-8444-555555555555"
                },
                "identity": {
                    "driver_id": "bacnet-ip", "package_version": "0.1.0",
                    "package_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "ipc_contract_version": "1.0",
                    "capabilities": ["point.read", "point.write", "point.poll_batch", "history.read",
                        "schedule.discover", "schedule.details.read", "schedule.calendar.read",
                        "diagnostics.read","cov.client.subscription"]
                },
                "restart": {"max_restarts": 0, "initial_backoff_ms": 100, "maximum_backoff_ms": 500}
            }],
            "profiles": [{
                "profile_id": "bacnet-ip-v1", "template_worker_id": "bacnet-ip-template",
                "driver_id": "bacnet-ip", "config_schema_version": 1,
                "config_schema": {
                    "protocol": "string", "host": "string", "port": "unsigned_integer",
                    "local_port": "unsigned_integer", "network_number": "unsigned_integer", "device_instance": "unsigned_integer",
                    "timeout_ms": "unsigned_integer"
                }
            }]
        });
        let registry_bytes = serde_json::to_vec(&registry_document).unwrap();
        let registry_path = state_dir.path().join("worker-registry.json");
        fs::write(&registry_path, &registry_bytes).unwrap();
        set_mode(&registry_path, 0o600);
        let registry_digest = format!("{:x}", Sha256::digest(&registry_bytes));
        let registry = WorkerRegistry::load(&registry_path, &registry_digest).unwrap();
        let descriptor = DriverInstanceDescriptor::parse(&json!({
            "profile_id": "bacnet-ip-v1",
            "installation_id": "install-bacnet-learn-e2e",
            "project_id": "project-bacnet-learn-e2e",
            "station_id": "station-bacnet-learn-e2e",
            "driver_instance_id": "driver-bacnet-learn-e2e",
            "generation": 1,
            "config_schema_version": 1,
            "config": {
                "protocol": "bacnet-ip", "host": "127.0.0.1", "port": 47808,
                "local_port": local_port, "network_number": 1, "device_instance": 4194303, "timeout_ms": 10000
            }
        }))
        .unwrap();
        let prepared = registry.prepare_instance(&descriptor).unwrap();
        // Keep the signed BACnet Network Number all the way through profile
        // resolution; the C Worker must never infer a default network.
        assert_eq!(
            prepared
                .spec
                .initial_config
                .as_ref()
                .and_then(|config| config["network_number"].as_u64()),
            Some(1)
        );
        let worker_id = prepared.spec.id.clone();
        let mut supervisor = WorkerSupervisor::new();
        supervisor
            .start(prepared.spec)
            .expect("start real C Worker");
        wait_until_running(&mut supervisor, &worker_id);
        let state_dir = PrivateStateDir {
            _dir: state_dir,
            worker_root,
        };
        (supervisor, worker_id, simulator, state_dir)
    }

    struct RealWorkerHostClient {
        supervisor: Mutex<WorkerSupervisor>,
        worker_id: String,
        requests: Mutex<Vec<(u64, u64, usize)>>,
        last_worker_error: Mutex<Option<String>>,
    }

    impl HostControlRequestClient for RealWorkerHostClient {
        fn request(&self, body: Vec<u8>, _timeout: Duration) -> io::Result<Vec<u8>> {
            let request: Value = serde_json::from_slice(&body).map_err(io::Error::other)?;
            let request_id = request["request_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let payload = &request["payload"];
            let operation = request["operation"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing Host Control operation"))?;
            let (command_kind, worker_payload, timeout) = match operation {
                "learn_bacnet_points" => (
                    "enumerate_point_objects",
                    json!({
                        "device_instance": payload["device_instance"],
                        "timeout_ms": payload["timeout_ms"],
                        "offset": payload["offset"],
                        "limit": payload["limit"]
                    }),
                    Duration::from_secs(17),
                ),
                "who_has_bacnet_objects" => {
                    ("who_has", payload["probe"].clone(), Duration::from_secs(20))
                }
                _ => return Err(io::Error::other("unexpected Host Control operation")),
            };
            let frame = match self.supervisor.lock().unwrap().request_worker_command(
                &self.worker_id,
                command_kind,
                worker_payload,
                timeout,
            ) {
                Ok(frame) => frame,
                Err(error) => {
                    let detail = format!("{error:?}");
                    *self.last_worker_error.lock().unwrap() = Some(detail.clone());
                    return Err(io::Error::other(detail));
                }
            };
            let envelope = IpcEnvelope::parse(&frame)
                .map_err(|error| io::Error::other(format!("{error:?}")))?;
            let expected_kind = if operation == "who_has_bacnet_objects" {
                "who_has_result"
            } else {
                "point_object_enumeration_result"
            };
            if envelope.kind != expected_kind {
                let detail = format!(
                    "unexpected BACnet Worker response kind: {}; payload: {}",
                    envelope.kind, envelope.payload
                );
                *self.last_worker_error.lock().unwrap() = Some(detail.clone());
                return Err(io::Error::other(detail));
            }
            let response = json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_MUTATION_VERSION,
                "request_id": request_id,
                "ok": true,
                "result": {
                    "worker_id": self.worker_id,
                    "runtime_generation": 1,
                    "result": envelope.payload
                }
            });
            let encoded = serde_json::to_vec(&response).map_err(io::Error::other)?;
            if operation == "learn_bacnet_points" {
                let offset = payload["offset"].as_u64().unwrap_or(0);
                let limit = payload["limit"].as_u64().unwrap_or(0);
                self.requests
                    .lock()
                    .unwrap()
                    .push((offset, limit, encoded.len()));
            }
            if encoded.len() > MAX_HOST_CONTROL_RESPONSE_BYTES {
                return serde_json::to_vec(&json!({
                    "contract": HOST_CONTROL_CONTRACT,
                    "version": HOST_CONTROL_MUTATION_VERSION,
                    "request_id": request_id,
                    "ok": false,
                    "error": {"code": "response_too_large"}
                }))
                .map_err(io::Error::other);
            }
            Ok(encoded)
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires pinned BACnet simulator, C Worker and a Linux BACnet interface"]
    async fn http_tree_to_real_c_worker_paged_learn() {
        let worker_path = PathBuf::from(std::env::var_os("AVIC_BACNET_C_WORKER_PATH").unwrap());
        let simulator_path = PathBuf::from(std::env::var_os("AVIC_BACNET_SIMULATOR_PATH").unwrap());
        let interface_name = std::env::var("AVIC_BACNET_INTERFACE").unwrap();
        let (mut supervisor, worker_id, _simulator, _state_dir) =
            start_real_worker(worker_path, simulator_path, &interface_name);

        let discover_frame = supervisor.request_worker_command(
            &worker_id, "discover",
            json!({"low_device_instance": DEVICE_INSTANCE, "high_device_instance": DEVICE_INSTANCE,
                "timeout_ms": 5000, "max_devices": 16}),
            Duration::from_secs(12)
        ).expect("BACnet Device Manager discovery");
        let discovery = IpcEnvelope::parse(&discover_frame).unwrap();
        assert_eq!(discovery.kind, "discover_result");
        let devices = discovery.payload["devices"]
            .as_array()
            .expect("Device Manager records");
        let device = devices
            .iter()
            .find(|entry| entry["device_instance"] == DEVICE_INSTANCE)
            .expect("Discover must return the requested device instance");
        let expected_count = device["properties"]["object_list_count"]["value"]
            .as_u64()
            .expect("Object_List count from Device Manager");

        let client = Arc::new(RealWorkerHostClient {
            supervisor: Mutex::new(supervisor),
            worker_id: worker_id.clone(),
            requests: Mutex::new(Vec::new()),
            last_worker_error: Mutex::new(None),
        });
        let supervisors = SupervisorWorkerRegistry::new();
        supervisors
            .register(
                SupervisorStationKey {
                    project_id: "site-a".into(),
                    application_id: "scada-app".into(),
                    station_id: "station-a".into(),
                },
                "host-a",
                client.clone(),
            )
            .unwrap();
        let (app, _root) = fixture_router_with_protocol_for_e2e(supervisors, "bacnet");
        let principal = EngineeringPrincipal::new_scoped(
            "learn-engineer",
            [
                DRIVER_CONFIGURE_SCOPE.to_owned(),
                DRIVER_READ_SCOPE.to_owned(),
            ],
            ["host-a".to_owned()],
            ["site-a".to_owned()],
            [("site-a".to_owned(), "station-a".to_owned())],
        );
        let response = app.clone().layer(Extension(principal)).oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-bacnet/points/learn")
                .header("content-type", "application/json")
                .body(Body::from(json!({"device_instance": DEVICE_INSTANCE}).to_string()))
                .unwrap()
        ).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "HTTP Learn response: {}",
            String::from_utf8_lossy(&body)
        );
        let learned: Value = serde_json::from_slice(&body).unwrap();
        let result = &learned["worker"]["result"];
        let objects = result["objects"].as_array().expect("complete Object_List");
        let names = result["object_names"]
            .as_array()
            .expect("Object_Name phase");
        let properties = result["object_properties"]
            .as_array()
            .expect("Learn properties");
        assert_eq!(
            objects.len() as u64,
            expected_count,
            "no Object_List omissions"
        );
        assert_eq!(
            names.len(),
            objects.len(),
            "one Object_Name result per object"
        );
        assert_eq!(result["object_count"].as_u64(), Some(expected_count));
        assert_eq!(objects.len() as u64, expected_count);
        assert!(
            objects
                .iter()
                .any(|object| object["object_type"].as_u64() == Some(8)
                    && object["object_instance"].as_u64() == Some(DEVICE_INSTANCE)),
            "the discovered Device object must remain in Object_List"
        );
        for (index, object) in objects.iter().enumerate() {
            assert_eq!(
                object["array_index"].as_u64(),
                Some(index as u64 + 1),
                "Object_List array indexes must be contiguous and ordered"
            );
        }
        assert_eq!(result["complete"].as_bool(), Some(true));
        assert!(result["pages_collected"].as_u64().unwrap_or(0) >= 1);

        let mut object_keys = BTreeSet::new();
        for object in objects {
            let key = (
                object["object_type"].as_u64().unwrap(),
                object["object_instance"].as_u64().unwrap(),
            );
            assert!(
                object_keys.insert(key),
                "duplicate BACnet object identifier: {key:?}"
            );
        }
        let mut name_keys = BTreeSet::new();
        for item in names {
            let object = &item["object"];
            let key = (
                object["object_type"].as_u64().unwrap(),
                object["object_instance"].as_u64().unwrap(),
            );
            assert!(
                name_keys.insert(key),
                "duplicate Object_Name result: {key:?}"
            );
            assert!(
                object_keys.contains(&key),
                "Object_Name references an unknown object: {key:?}"
            );
            assert_eq!(item["property_id"].as_u64(), Some(77));
            assert_eq!(item["array_index"].as_u64(), Some(4294967295));
            assert_eq!(item["status"].as_str(), Some("success"));
            assert!(
                item["typed_value"]["value"].as_str().is_some(),
                "every learned Object_Name must be a typed string"
            );
        }
        assert_eq!(
            name_keys.len(),
            object_keys.len(),
            "Object_Name coverage must be exact"
        );

        let mut property_keys = BTreeSet::new();
        for item in properties {
            let object = &item["object"];
            let key = (
                object["object_type"]
                    .as_u64()
                    .expect("property object type"),
                object["object_instance"]
                    .as_u64()
                    .expect("property object instance"),
            );
            assert!(
                object_keys.contains(&key),
                "discovery property references an unknown object: {key:?}"
            );
            let property_id = item["property_id"].as_u64().expect("discovery property id");
            let array_index = item["array_index"]
                .as_u64()
                .expect("discovery property array index");
            assert!(
                property_keys.insert((key.0, key.1, property_id, array_index)),
                "duplicate discovery property row: {key:?}, property {property_id}"
            );
        }
        assert!(
            properties
                .iter()
                .any(|item| item["object"]["object_type"].as_u64() == Some(8)
                    && item["object"]["object_instance"].as_u64() == Some(DEVICE_INSTANCE)
                    && item["property_id"].as_u64() == Some(28)
                    && item["status"].as_str() == Some("success")),
            "Device Description must be present in the Niagara discovery-property phase"
        );

        let requests = client.requests.lock().unwrap().clone();
        assert!(
            !requests.is_empty(),
            "HTTP Learn must reach the real C Worker"
        );
        assert!(
            requests
                .iter()
                .all(|(_, limit, _)| (1..=40).contains(limit)),
            "all page sizes must remain bounded to 1..=40: {requests:?}"
        );
        for window in requests.windows(2) {
            let (previous_offset, previous_limit, _) = window[0];
            let (offset, limit, _) = window[1];
            if offset == previous_offset {
                assert!(
                    limit < previous_limit,
                    "same-cursor retry must strictly reduce page size: {requests:?}"
                );
            } else {
                assert_eq!(
                    offset,
                    previous_offset + previous_limit,
                    "successful pages must advance contiguously: {requests:?}"
                );
            }
        }
        assert!(
            requests
                .iter()
                .any(|(_, _, bytes)| *bytes > MAX_HOST_CONTROL_RESPONSE_BYTES),
            "fixture must exercise the real Host Control 64 KiB replacement path"
        );
        assert!(
            requests.iter().any(|(_, limit, _)| *limit < 40),
            "fixture must exercise adaptive Learn page backoff"
        );

        // Exercise Who-Has against a known Analog Input created by the
        // pinned BACnet simulator fixture, and prove that Learn discovered it.
        // The first non-Device Object_List entry may be a Network Port object,
        // which the sample server does not expose through its classic object
        // lookup path for I-Have responses.
        let who_has_target = objects
            .iter()
            .find(|object| {
                object["object_type"].as_u64() == Some(0)
                    && (1000..1120)
                        .contains(&object["object_instance"].as_u64().unwrap_or(u64::MAX))
            })
            .expect("Learn must contain a simulator Analog Input object");
        let who_has_object_type = who_has_target["object_type"].as_u64().unwrap();
        let who_has_object_instance = who_has_target["object_instance"].as_u64().unwrap();

        // Exercise Who-Has exactly once through the Engineering HTTP route.
        // A preceding direct APDU consumes a second simulator response window
        // and makes this end-to-end check depend on duplicate device replies,
        // rather than proving the actual Tree → API → Supervisor → C Worker path.

        let who_has_response = app
            .clone()
            .layer(Extension(EngineeringPrincipal::new_scoped(
                "learn-engineer",
                [
                    DRIVER_CONFIGURE_SCOPE.to_owned(),
                    DRIVER_READ_SCOPE.to_owned(),
                ],
                ["host-a".to_owned()],
                ["site-a".to_owned()],
                [("site-a".to_owned(), "station-a".to_owned())],
            )))
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v1/projects/site-a/applications/scada-app/stations/station-a/drivers/driver-bacnet/device-manager/who-has")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({
                        "object_identifier": {
                            "object_type": who_has_object_type,
                            "object_instance": who_has_object_instance
                        },
                        "object_name": null,
                        "low_device_instance": DEVICE_INSTANCE,
                        "high_device_instance": DEVICE_INSTANCE,
                        "response_window_ms": 1500
                    }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let who_has_status = who_has_response.status();
        let who_has_body = to_bytes(who_has_response.into_body(), 128 * 1024)
            .await
            .unwrap();
        assert_eq!(
            who_has_status,
            StatusCode::OK,
            "HTTP Who-Has response: {}; Worker detail: {:?}",
            String::from_utf8_lossy(&who_has_body),
            client.last_worker_error.lock().unwrap()
        );
        let who_has: Value = serde_json::from_slice(&who_has_body).unwrap();
        let results = who_has["who_has"]["results"]
            .as_array()
            .expect("Who-Has I-Have response array");
        assert!(
            results.iter().any(|item| {
                item["device_instance"].as_u64() == Some(DEVICE_INSTANCE)
                    && item["object_type"].as_u64() == Some(who_has_object_type)
                    && item["object_instance"].as_u64() == Some(who_has_object_instance)
                    && item["source_address"]
                        .as_str()
                        .is_some_and(|value| !value.is_empty())
            }),
            "HTTP Device Manager Who-Has must return I-Have for learned object {who_has_object_type}:{who_has_object_instance}; response: {who_has:?}"
        );
    }
}

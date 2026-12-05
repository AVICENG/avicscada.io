//! Provider-neutral contracts for the AVIC engineering AI boundary.
//!
//! These are proposal and authorization contracts only. They do not execute
//! tools, mutate projects, access workers, or issue runtime commands.

use crate::durable_project_store::{DurableProjectStore, DurableProjectStoreError};
use crate::project_model::{Application, ApplicationKind, ExecutionTarget, FbdPage, SystemProject};
use crate::BlockTypeRegistry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::net::IpAddr;

pub const AI_ASSISTANT_SCHEMA_VERSION: u16 = 1;
pub const MAX_AI_ID_BYTES: usize = 128;
pub const MAX_AI_TEXT_BYTES: usize = 16 * 1024;
pub const MAX_AI_OPERATIONS: usize = 256;
pub const MAX_AI_EVIDENCE: usize = 512;

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_AI_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

fn bounded_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiRequestScope {
    pub project_id: String,
    pub expected_project_revision: u64,
    pub application_id: Option<String>,
    pub expected_application_revision: Option<u64>,
    pub station_id: Option<String>,
    pub target_id: Option<String>,
}

impl AiRequestScope {
    pub fn validate(&self) -> Result<(), AiContractError> {
        if !valid_id(&self.project_id) || self.expected_project_revision == 0 {
            return Err(AiContractError::InvalidScope);
        }
        if self
            .application_id
            .as_deref()
            .is_some_and(|id| !valid_id(id))
            || self.station_id.as_deref().is_some_and(|id| !valid_id(id))
            || self.target_id.as_deref().is_some_and(|id| !valid_id(id))
            || self.application_id.is_some() != self.expected_application_revision.is_some()
            || self.expected_application_revision == Some(0)
        {
            return Err(AiContractError::InvalidScope);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiCapability {
    ReadProjectContext,
    ReadNetworkInventory,
    ReadDiscoveryResults,
    ReadPointCatalog,
    ReadAlarmsAndHistory,
    ReadEngineeringDocuments,
    ProposeNetworkConfiguration,
    ProposeFbdGraphChange,
    ProposeGraphicBinding,
    ProposeDocumentDraft,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiRequest {
    pub schema_version: u16,
    pub request_id: String,
    pub authenticated_principal: String,
    pub scope: AiRequestScope,
    pub user_intent: String,
    pub requested_capabilities: BTreeSet<AiCapability>,
}

impl AiRequest {
    pub fn validate(&self) -> Result<(), AiContractError> {
        if self.schema_version != AI_ASSISTANT_SCHEMA_VERSION
            || !valid_id(&self.request_id)
            || !valid_id(&self.authenticated_principal)
            || !bounded_text(&self.user_intent, MAX_AI_TEXT_BYTES)
        {
            return Err(AiContractError::InvalidRequest);
        }
        self.scope.validate()
    }
}


/// Trusted, non-serializable authorization envelope created only inside the
/// Engineering Core after the authenticated Gateway has verified identity,
/// grants, scope and edition policy. The model-facing AiRequest is untrusted:
/// requested_capabilities records intent, never authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiAuthorizedRequest {
    request: AiRequest,
    authorized_capabilities: BTreeSet<AiCapability>,
}

impl AiAuthorizedRequest {
    /// Internal construction boundary. A future Rust Gateway adapter must call
    /// this only after session authentication and authoritative RBAC evaluation.
    /// External crates and model/provider payloads cannot construct this type.
    pub(crate) fn from_trusted_gateway(
        request: AiRequest,
        granted_capabilities: BTreeSet<AiCapability>,
    ) -> Result<Self, AiContractError> {
        request.validate()?;
        if !granted_capabilities.is_subset(&request.requested_capabilities) {
            return Err(AiContractError::CapabilityGrantExceedsRequest);
        }
        Ok(Self { request, authorized_capabilities: granted_capabilities })
    }

    pub fn request(&self) -> &AiRequest { &self.request }

    pub fn scope(&self) -> &AiRequestScope { &self.request.scope }

    pub fn allows(&self, capability: AiCapability) -> bool {
        self.authorized_capabilities.contains(&capability)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiEvidenceRef {
    pub source_kind: AiEvidenceKind,
    pub source_id: String,
    pub revision: Option<u64>,
    pub excerpt: Option<String>,
}

impl AiEvidenceRef {
    fn validate(&self) -> Result<(), AiContractError> {
        if !valid_id(&self.source_id)
            || self.revision == Some(0)
            || self
                .excerpt
                .as_deref()
                .is_some_and(|value| value.len() > MAX_AI_TEXT_BYTES)
        {
            return Err(AiContractError::InvalidEvidence);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiEvidenceKind {
    Project,
    Application,
    Station,
    NetworkInterface,
    Device,
    Point,
    FbdBlock,
    FbdConnection,
    Alarm,
    Event,
    HistoryRange,
    DocumentFragment,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum AiProposedOperation {
    NetworkDiagnostic {
        interface_id: String,
        diagnostic: String,
    },
    NetworkConfiguration {
        interface_id: String,
        expected_interface_revision: u64,
        address: Option<String>,
        prefix_length: Option<u8>,
        gateway: Option<String>,
    },
    FbdGraphReplacement {
        application_id: String,
        expected_application_revision: u64,
        graph: Box<crate::FbdGraph>,
    },
    GraphicSignalBinding {
        document_id: String,
        element_id: String,
        signal_id: String,
        expected_document_revision: u64,
    },
    DocumentDraft {
        document_id: String,
        draft_text: String,
    },
}

impl AiProposedOperation {
    fn validate(&self) -> Result<(), AiContractError> {
        match self {
            Self::NetworkDiagnostic {
                interface_id,
                diagnostic,
            } => {
                if !valid_id(interface_id) || !bounded_text(diagnostic, 2048) {
                    return Err(AiContractError::InvalidOperation);
                }
            }
            Self::NetworkConfiguration {
                interface_id,
                expected_interface_revision,
                prefix_length,
                address,
                gateway,
            } => {
                let parsed_address = address
                    .as_deref()
                    .map(str::parse::<IpAddr>)
                    .transpose()
                    .map_err(|_| AiContractError::InvalidOperation)?;
                let parsed_gateway = gateway
                    .as_deref()
                    .map(str::parse::<IpAddr>)
                    .transpose()
                    .map_err(|_| AiContractError::InvalidOperation)?;
                let prefix_invalid = match (prefix_length, parsed_address) {
                    (Some(prefix), Some(IpAddr::V4(_))) => *prefix > 32,
                    (Some(prefix), Some(IpAddr::V6(_))) => *prefix > 128,
                    _ => false,
                };
                let family_mismatch = matches!(
                    (parsed_address, parsed_gateway),
                    (Some(IpAddr::V4(_)), Some(IpAddr::V6(_)))
                        | (Some(IpAddr::V6(_)), Some(IpAddr::V4(_)))
                );
                if !valid_id(interface_id)
                    || *expected_interface_revision == 0
                    || prefix_invalid
                    || family_mismatch
                    || (address.is_none() && prefix_length.is_none() && gateway.is_none())
                {
                    return Err(AiContractError::InvalidOperation);
                }
            }
            Self::FbdGraphReplacement {
                application_id,
                expected_application_revision,
                ..
            } => {
                if !valid_id(application_id) || *expected_application_revision == 0 {
                    return Err(AiContractError::InvalidOperation);
                }
            }
            Self::GraphicSignalBinding {
                document_id,
                element_id,
                signal_id,
                expected_document_revision,
            } => {
                if !valid_id(document_id)
                    || !valid_id(element_id)
                    || !valid_id(signal_id)
                    || *expected_document_revision == 0
                {
                    return Err(AiContractError::InvalidOperation);
                }
            }
            Self::DocumentDraft {
                document_id,
                draft_text,
            } => {
                if !valid_id(document_id) || !bounded_text(draft_text, MAX_AI_TEXT_BYTES) {
                    return Err(AiContractError::InvalidOperation);
                }
            }
        }
        Ok(())
    }
}


impl AiProposedOperation {
    /// Capability required for this operation. The request's capabilities must
    /// already have been filtered by the authenticated Rust Gateway/RBAC policy;
    /// this check prevents the model from expanding that approved request scope.
    fn required_capability(&self) -> AiCapability {
        match self {
            Self::NetworkDiagnostic { .. } => AiCapability::ReadNetworkInventory,
            Self::NetworkConfiguration { .. } => AiCapability::ProposeNetworkConfiguration,
            Self::FbdGraphReplacement { .. } => AiCapability::ProposeFbdGraphChange,
            Self::GraphicSignalBinding { .. } => AiCapability::ProposeGraphicBinding,
            Self::DocumentDraft { .. } => AiCapability::ProposeDocumentDraft,
        }
    }
}


/// Closed allow-list for model tool selection. No arbitrary URL, shell,
/// filesystem, SQL, worker, or runtime-command tool is exposed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiToolId {
    ReadProjectContext, ReadNetworkInventory, ReadDiscoveryResults, ReadPointCatalog,
    ReadAlarmsAndHistory, ReadEngineeringDocuments, ProposeNetworkConfiguration,
    ProposeFbdGraphChange, ProposeGraphicBinding, ProposeDocumentDraft,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiToolExecutionClass { ReadOnly, ProposalOnly }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiToolDescriptor {
    pub id: AiToolId,
    pub required_capability: AiCapability,
    pub execution_class: AiToolExecutionClass,
    pub requires_application_scope: bool,
}
const AI_TOOL_DESCRIPTORS: [AiToolDescriptor; 10] = [
    AiToolDescriptor { id: AiToolId::ReadProjectContext, required_capability: AiCapability::ReadProjectContext, execution_class: AiToolExecutionClass::ReadOnly, requires_application_scope: false },
    AiToolDescriptor { id: AiToolId::ReadNetworkInventory, required_capability: AiCapability::ReadNetworkInventory, execution_class: AiToolExecutionClass::ReadOnly, requires_application_scope: false },
    AiToolDescriptor { id: AiToolId::ReadDiscoveryResults, required_capability: AiCapability::ReadDiscoveryResults, execution_class: AiToolExecutionClass::ReadOnly, requires_application_scope: false },
    AiToolDescriptor { id: AiToolId::ReadPointCatalog, required_capability: AiCapability::ReadPointCatalog, execution_class: AiToolExecutionClass::ReadOnly, requires_application_scope: false },
    AiToolDescriptor { id: AiToolId::ReadAlarmsAndHistory, required_capability: AiCapability::ReadAlarmsAndHistory, execution_class: AiToolExecutionClass::ReadOnly, requires_application_scope: false },
    AiToolDescriptor { id: AiToolId::ReadEngineeringDocuments, required_capability: AiCapability::ReadEngineeringDocuments, execution_class: AiToolExecutionClass::ReadOnly, requires_application_scope: false },
    AiToolDescriptor { id: AiToolId::ProposeNetworkConfiguration, required_capability: AiCapability::ProposeNetworkConfiguration, execution_class: AiToolExecutionClass::ProposalOnly, requires_application_scope: false },
    AiToolDescriptor { id: AiToolId::ProposeFbdGraphChange, required_capability: AiCapability::ProposeFbdGraphChange, execution_class: AiToolExecutionClass::ProposalOnly, requires_application_scope: true },
    AiToolDescriptor { id: AiToolId::ProposeGraphicBinding, required_capability: AiCapability::ProposeGraphicBinding, execution_class: AiToolExecutionClass::ProposalOnly, requires_application_scope: true },
    AiToolDescriptor { id: AiToolId::ProposeDocumentDraft, required_capability: AiCapability::ProposeDocumentDraft, execution_class: AiToolExecutionClass::ProposalOnly, requires_application_scope: false },
];
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiToolInvocation { pub tool_id: AiToolId, pub scope: AiRequestScope }

/// Immutable allow-list. Admission only; the host must separately implement
/// and audit each tool. This registry never executes tools itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct AiToolRegistry;
impl AiToolRegistry {
    pub fn standard() -> Self { Self }
    pub fn get(&self, id: AiToolId) -> &'static AiToolDescriptor {
        AI_TOOL_DESCRIPTORS.iter().find(|d| d.id == id)
            .expect("every AiToolId variant must have a descriptor")
    }
    pub fn descriptors(&self) -> &'static [AiToolDescriptor] { &AI_TOOL_DESCRIPTORS }
    pub fn authorize(&self, request: &AiAuthorizedRequest, invocation: &AiToolInvocation)
        -> Result<&'static AiToolDescriptor, AiContractError>
    {
        request.request.validate()?;
        invocation.scope.validate()?;
        if invocation.scope != request.request.scope { return Err(AiContractError::ToolScopeMismatch); }
        let descriptor = self.get(invocation.tool_id);
        if !request.allows(descriptor.required_capability) {
            return Err(AiContractError::CapabilityNotRequested);
        }
        if descriptor.requires_application_scope && request.request.scope.application_id.is_none() {
            return Err(AiContractError::ToolRequiresApplicationScope);
        }
        Ok(descriptor)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiChangeSetState {
    Proposed,
    Previewed,
    Validated,
    Approved,
    Applied,
    Rejected,
    Stale,
    Expired,
    ValidationFailed,
    ApplyFailed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiChangeSet {
    pub schema_version: u16,
    pub change_set_id: String,
    pub request_id: String,
    pub scope: AiRequestScope,
    pub state: AiChangeSetState,
    pub operations: Vec<AiProposedOperation>,
    pub evidence: Vec<AiEvidenceRef>,
    pub rationale: String,
    /// Hash of canonical serialized content, assigned by the service layer.
    pub content_sha256: Option<String>,
}

impl AiChangeSet {
    pub fn validate(&self) -> Result<(), AiContractError> {
        if self.schema_version != AI_ASSISTANT_SCHEMA_VERSION
            || !valid_id(&self.change_set_id)
            || !valid_id(&self.request_id)
            || !bounded_text(&self.rationale, MAX_AI_TEXT_BYTES)
            || self.operations.is_empty()
            || self.operations.len() > MAX_AI_OPERATIONS
            || self.evidence.len() > MAX_AI_EVIDENCE
            || self.content_sha256.as_deref().is_some_and(|hash| {
                hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            return Err(AiContractError::InvalidChangeSet);
        }
        self.scope.validate()?;
        for operation in &self.operations {
            operation.validate()?;
        }
        for evidence in &self.evidence {
            evidence.validate()?;
        }
        Ok(())
    }

    /// Validate FBD proposals with the canonical block registry and bind each
    /// graph replacement to the exact Application revision in the request scope.
    pub fn validate_with_registry(
        &self,
        registry: &BlockTypeRegistry,
    ) -> Result<(), AiContractError> {
        self.validate()?;
        for operation in &self.operations {
            if let AiProposedOperation::FbdGraphReplacement {
                application_id,
                expected_application_revision,
                graph,
            } = operation
            {
                if self.scope.application_id.as_deref() != Some(application_id)
                    || self.scope.expected_application_revision
                        != Some(*expected_application_revision)
                {
                    return Err(AiContractError::OperationScopeMismatch);
                }
                registry
                    .validate_graph(graph)
                    .map_err(|_| AiContractError::InvalidFbdGraph)?;
            }
        }
        Ok(())
    }

    /// Validate an untrusted model response against the exact authenticated
    /// request envelope. A model may only submit a fresh PROPOSED Change Set;
    /// lifecycle state and integrity hash are assigned by trusted Rust services.
    ///
    /// This checks the trusted grant set, not user-supplied requested capabilities.
    /// The trusted Gateway must derive grants from verified session/RBAC/license policy.
    pub fn validate_model_proposal(
        &self,
        request: &AiAuthorizedRequest,
        registry: &BlockTypeRegistry,
    ) -> Result<(), AiContractError> {
        request.request.validate()?;
        if self.request_id != request.request.request_id || self.scope != request.request.scope {
            return Err(AiContractError::RequestBindingMismatch);
        }
        if self.state != AiChangeSetState::Proposed {
            return Err(AiContractError::ModelControlledLifecycle);
        }
        if self.content_sha256.is_some() {
            return Err(AiContractError::ModelSuppliedIntegrityHash);
        }
        self.validate_with_registry(registry)?;
        for operation in &self.operations {
            if !request.allows(operation.required_capability())
            {
                return Err(AiContractError::CapabilityNotRequested);
            }
        }
        Ok(())
    }

    // Deliberately no approve/apply method: those transitions belong to
    // authenticated approval and domain services.
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiApproval {
    pub change_set_id: String,
    pub content_sha256: String,
    pub approving_principal: String,
    pub expected_project_revision: u64,
    pub expected_application_revision: Option<u64>,
    pub approval_reason: String,
}

impl AiApproval {
    pub fn validate(&self) -> Result<(), AiContractError> {
        if !valid_id(&self.change_set_id)
            || !valid_id(&self.approving_principal)
            || self.content_sha256.len() != 64
            || !self
                .content_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || self.expected_project_revision == 0
            || self.expected_application_revision == Some(0)
            || !bounded_text(&self.approval_reason, 2048)
        {
            return Err(AiContractError::InvalidApproval);
        }
        Ok(())
    }
}

pub const MAX_AI_CONTEXT_BLOCKS: usize = 10_000;
pub const MAX_AI_CONTEXT_CONNECTIONS: usize = 20_000;

/// Read-only, revision-pinned project/FBD context. No live values, credentials,
/// network inventory, or physical command capabilities are included.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiContextSnapshot {
    pub schema_version: u16,
    pub project_id: String,
    pub project_name: String,
    pub project_revision: u64,
    pub applications: Vec<AiApplicationContext>,
    pub evidence: Vec<AiEvidenceRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiApplicationContext {
    pub application_id: String,
    pub name: String,
    pub kind: ApplicationKind,
    pub target: ExecutionTarget,
    pub revision: u64,
    pub pages: Vec<AiPageContext>,
    pub graph: AiFbdContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiPageContext {
    pub page_id: String,
    pub label: String,
    pub order: u32,
    pub block_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiFbdContext {
    pub blocks: Vec<crate::GraphBlock>,
    pub connections: Vec<crate::GraphConnection>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AiContextError {
    InvalidScope,
    ProjectRevisionMismatch { expected: u64, actual: u64 },
    ApplicationNotFound(String),
    ApplicationRevisionMismatch { expected: u64, actual: u64 },
    ContextTooLarge,
    TargetNotFound(String),
    TargetMismatch(String),
    StationNotFound(String),
    Store(String),
}

impl From<DurableProjectStoreError> for AiContextError {
    fn from(error: DurableProjectStoreError) -> Self {
        Self::Store(format!("{error:?}"))
    }
}

fn application_targets(application: &Application, target_id: &str) -> bool {
    match &application.target {
        ExecutionTarget::ScadaHost { host_id } => host_id == target_id,
        ExecutionTarget::Controller { controller_id }
        | ExecutionTarget::ControllerStation { controller_id, .. } => controller_id == target_id,
    }
}

fn application_matches_scope(application: &Application, scope: &AiRequestScope) -> bool {
    if let Some(station_id) = scope.station_id.as_deref() {
        match &application.target {
            ExecutionTarget::ControllerStation {
                controller_id: _,
                station_id: bound_station_id,
            } if bound_station_id == station_id => {}
            _ => return false,
        }
    }
    scope.target_id.as_deref().map_or(true, |target_id| {
        application_targets(application, target_id)
    })
}

/// Build a bounded context from a canonical model. Read-only; no model calls.
pub fn build_project_context(
    project: &SystemProject,
    scope: &AiRequestScope,
) -> Result<AiContextSnapshot, AiContextError> {
    scope.validate().map_err(|_| AiContextError::InvalidScope)?;
    // Station-scoped context is admitted only through an explicit
    // ControllerStation target in the canonical project model.
    if project.id != scope.project_id {
        return Err(AiContextError::InvalidScope);
    }
    if project.revision != scope.expected_project_revision {
        return Err(AiContextError::ProjectRevisionMismatch {
            expected: scope.expected_project_revision,
            actual: project.revision,
        });
    }

    let selected: Vec<&Application> = match scope.application_id.as_deref() {
        Some(application_id) => {
            let application = project
                .applications
                .iter()
                .find(|application| application.id == application_id)
                .ok_or_else(|| AiContextError::ApplicationNotFound(application_id.to_owned()))?;
            let expected = scope
                .expected_application_revision
                .ok_or(AiContextError::InvalidScope)?;
            if application.revision != expected {
                return Err(AiContextError::ApplicationRevisionMismatch {
                    expected,
                    actual: application.revision,
                });
            }
            if !application_matches_scope(application, scope) {
                if let Some(station_id) = scope.station_id.as_deref() {
                    return Err(AiContextError::StationNotFound(station_id.to_owned()));
                }
                if let Some(target_id) = scope.target_id.as_deref() {
                    return Err(AiContextError::TargetMismatch(target_id.to_owned()));
                }
                return Err(AiContextError::InvalidScope);
            }
            vec![application]
        }
        None => {
            let applications: Vec<&Application> = project
                .applications
                .iter()
                .filter(|application| application_matches_scope(application, scope))
                .collect();
            if applications.is_empty() {
                if let Some(station_id) = scope.station_id.as_deref() {
                    return Err(AiContextError::StationNotFound(station_id.to_owned()));
                }
                if let Some(target_id) = scope.target_id.as_deref() {
                    return Err(AiContextError::TargetNotFound(target_id.to_owned()));
                }
            }
            applications
        }
    };

    let mut total_blocks = 0usize;
    let mut total_connections = 0usize;
    let mut applications = Vec::with_capacity(selected.len());
    let mut evidence = vec![AiEvidenceRef {
        source_kind: AiEvidenceKind::Project,
        source_id: project.id.clone(),
        revision: Some(project.revision),
        excerpt: Some(format!("System Project: {}", project.name)),
    }];

    for application in selected {
        total_blocks = total_blocks.saturating_add(application.graph.blocks.len());
        total_connections = total_connections.saturating_add(application.graph.connections.len());
        if total_blocks > MAX_AI_CONTEXT_BLOCKS || total_connections > MAX_AI_CONTEXT_CONNECTIONS {
            return Err(AiContextError::ContextTooLarge);
        }
        evidence.push(AiEvidenceRef {
            source_kind: AiEvidenceKind::Application,
            source_id: application.id.clone(),
            revision: Some(application.revision),
            excerpt: Some(format!("Application: {}", application.name)),
        });
        for block in &application.graph.blocks {
            evidence.push(AiEvidenceRef {
                source_kind: AiEvidenceKind::FbdBlock,
                source_id: format!("{}/{}", application.id, block.id),
                revision: Some(application.revision),
                excerpt: Some(format!("{} v{}", block.type_id, block.type_version)),
            });
        }
        for connection in &application.graph.connections {
            evidence.push(AiEvidenceRef {
                source_kind: AiEvidenceKind::FbdConnection,
                source_id: format!("{}/{}", application.id, connection.id),
                revision: Some(application.revision),
                excerpt: Some(format!(
                    "{}.{} -> {}.{}",
                    connection.source_block_id,
                    connection.source_port_id,
                    connection.target_block_id,
                    connection.target_port_id
                )),
            });
        }
        applications.push(AiApplicationContext {
            application_id: application.id.clone(),
            name: application.name.clone(),
            kind: application.kind,
            target: application.target.clone(),
            revision: application.revision,
            pages: application
                .pages
                .iter()
                .map(|page: &FbdPage| AiPageContext {
                    page_id: page.id.clone(),
                    label: page.label.clone(),
                    order: page.order,
                    block_ids: page.block_ids.clone(),
                })
                .collect(),
            graph: AiFbdContext {
                blocks: application.graph.blocks.clone(),
                connections: application.graph.connections.clone(),
            },
        });
    }

    Ok(AiContextSnapshot {
        schema_version: AI_ASSISTANT_SCHEMA_VERSION,
        project_id: project.id.clone(),
        project_name: project.name.clone(),
        project_revision: project.revision,
        applications,
        evidence,
    })
}

/// Load context from the durable Project Store. The store validates the
/// persisted project against the exact block registry before returning it.
pub fn load_project_context(
    store: &DurableProjectStore,
    scope: &AiRequestScope,
    registry: &BlockTypeRegistry,
) -> Result<AiContextSnapshot, AiContextError> {
    scope.validate().map_err(|_| AiContextError::InvalidScope)?;
    let project = store.load(&scope.project_id, registry)?;
    build_project_context(&project, scope)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AiContractError {
    InvalidScope,
    InvalidRequest,
    InvalidEvidence,
    InvalidOperation,
    InvalidChangeSet,
    InvalidFbdGraph,
    OperationScopeMismatch,
    RequestBindingMismatch,
    CapabilityNotRequested,
    ModelControlledLifecycle,
    ModelSuppliedIntegrityHash,
    ToolScopeMismatch,
    ToolRequiresApplicationScope,
    InvalidApproval,
    CapabilityGrantExceedsRequest,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FbdGraph;

    fn scope() -> AiRequestScope {
        AiRequestScope {
            project_id: "project-1".into(),
            expected_project_revision: 3,
            application_id: Some("app-1".into()),
            expected_application_revision: Some(7),
            station_id: None,
            target_id: None,
        }
    }

    #[test]
    fn request_requires_authenticated_principal_and_valid_revision_scope() {
        let request = AiRequest {
            schema_version: AI_ASSISTANT_SCHEMA_VERSION,
            request_id: "request-1".into(),
            authenticated_principal: "engineer-1".into(),
            scope: scope(),
            user_intent: "Explain this FBD graph".into(),
            requested_capabilities: [AiCapability::ReadProjectContext].into_iter().collect(),
        };
        assert_eq!(request.validate(), Ok(()));
        let mut stale = request;
        stale.scope.expected_project_revision = 0;
        assert_eq!(stale.validate(), Err(AiContractError::InvalidScope));
    }

    #[test]
    fn change_set_rejects_empty_operations_and_unbounded_evidence() {
        let change_set = AiChangeSet {
            schema_version: AI_ASSISTANT_SCHEMA_VERSION,
            change_set_id: "changes-1".into(),
            request_id: "request-1".into(),
            scope: scope(),
            state: AiChangeSetState::Proposed,
            operations: vec![],
            evidence: vec![],
            rationale: "Proposal".into(),
            content_sha256: None,
        };
        assert_eq!(
            change_set.validate(),
            Err(AiContractError::InvalidChangeSet)
        );
    }

    #[test]
    fn fbd_change_set_uses_canonical_registry_and_exact_application_scope() {
        let registry = crate::standard_logic_block_registry().expect("registry");
        let mut change_set = AiChangeSet {
            schema_version: AI_ASSISTANT_SCHEMA_VERSION,
            change_set_id: "changes-1".into(),
            request_id: "request-1".into(),
            scope: scope(),
            state: AiChangeSetState::Proposed,
            operations: vec![AiProposedOperation::FbdGraphReplacement {
                application_id: "app-1".into(),
                expected_application_revision: 7,
                graph: Box::new(FbdGraph::default()),
            }],
            evidence: vec![],
            rationale: "FBD proposal".into(),
            content_sha256: None,
        };
        assert_eq!(change_set.validate_with_registry(&registry), Ok(()));

        if let AiProposedOperation::FbdGraphReplacement { graph, .. } =
            &mut change_set.operations[0]
        {
            graph.blocks.push(crate::GraphBlock {
                id: "unknown-block".into(),
                type_id: "unregistered.block".into(),
                type_version: 1,
            });
        }
        assert_eq!(
            change_set.validate_with_registry(&registry),
            Err(AiContractError::InvalidFbdGraph)
        );

        if let AiProposedOperation::FbdGraphReplacement {
            application_id,
            graph,
            ..
        } = &mut change_set.operations[0]
        {
            *application_id = "other-app".into();
            **graph = FbdGraph::default();
        }
        assert_eq!(
            change_set.validate_with_registry(&registry),
            Err(AiContractError::OperationScopeMismatch)
        );
    }

    #[test]
    fn network_configuration_is_a_proposal_not_a_runtime_command() {
        let operation = AiProposedOperation::NetworkConfiguration {
            interface_id: "eth0".into(),
            expected_interface_revision: 2,
            address: Some("192.0.2.10".into()),
            prefix_length: Some(24),
            gateway: Some("192.0.2.1".into()),
        };
        assert_eq!(operation.validate(), Ok(()));
    }

    #[test]
    fn network_configuration_rejects_empty_and_invalid_prefix_proposals() {
        let empty = AiProposedOperation::NetworkConfiguration {
            interface_id: "eth0".into(),
            expected_interface_revision: 2,
            address: None,
            prefix_length: None,
            gateway: None,
        };
        assert_eq!(empty.validate(), Err(AiContractError::InvalidOperation));
        let invalid_prefix = AiProposedOperation::NetworkConfiguration {
            interface_id: "eth0".into(),
            expected_interface_revision: 2,
            address: Some("192.0.2.10".into()),
            prefix_length: Some(129),
            gateway: None,
        };
        assert_eq!(
            invalid_prefix.validate(),
            Err(AiContractError::InvalidOperation)
        );
    }

    #[test]
    fn network_configuration_rejects_invalid_addresses_and_mixed_families() {
        let invalid_address = AiProposedOperation::NetworkConfiguration {
            interface_id: "eth0".into(),
            expected_interface_revision: 2,
            address: Some("not-an-ip".into()),
            prefix_length: Some(24),
            gateway: None,
        };
        assert_eq!(
            invalid_address.validate(),
            Err(AiContractError::InvalidOperation)
        );

        let mixed_family = AiProposedOperation::NetworkConfiguration {
            interface_id: "eth0".into(),
            expected_interface_revision: 2,
            address: Some("192.0.2.10".into()),
            prefix_length: Some(24),
            gateway: Some("2001:db8::1".into()),
        };
        assert_eq!(
            mixed_family.validate(),
            Err(AiContractError::InvalidOperation)
        );
    }

    fn request_with_capabilities(capabilities: &[AiCapability]) -> AiRequest {
        AiRequest {
            schema_version: AI_ASSISTANT_SCHEMA_VERSION,
            request_id: "request-1".into(),
            authenticated_principal: "engineer-1".into(),
            scope: scope(),
            user_intent: "Prepare an engineering change".into(),
            requested_capabilities: capabilities.iter().copied().collect(),
        }
    }

    fn authorized_request_with_capabilities(capabilities: &[AiCapability]) -> AiAuthorizedRequest {
        let request = request_with_capabilities(capabilities);
        AiAuthorizedRequest::from_trusted_gateway(
            request,
            capabilities.iter().copied().collect(),
        ).expect("trusted test authorization")
    }

    fn proposed_change_set(operation: AiProposedOperation) -> AiChangeSet {
        AiChangeSet {
            schema_version: AI_ASSISTANT_SCHEMA_VERSION,
            change_set_id: "changes-1".into(),
            request_id: "request-1".into(),
            scope: scope(),
            state: AiChangeSetState::Proposed,
            operations: vec![operation],
            evidence: vec![],
            rationale: "Proposed after reviewing the selected project context".into(),
            content_sha256: None,
        }
    }


    #[test]
    fn ai_tool_registry_is_closed_and_enforces_capability_and_scope() {
        let registry = AiToolRegistry::standard();
        assert_eq!(registry.descriptors().len(), 10);
        let request = authorized_request_with_capabilities(&[AiCapability::ReadPointCatalog]);
        let read = AiToolInvocation { tool_id: AiToolId::ReadPointCatalog, scope: scope() };
        assert_eq!(registry.authorize(&request, &read).unwrap().execution_class, AiToolExecutionClass::ReadOnly);
        let escalation = AiToolInvocation { tool_id: AiToolId::ProposeNetworkConfiguration, scope: scope() };
        assert_eq!(registry.authorize(&request, &escalation).err(), Some(AiContractError::CapabilityNotRequested));
        let mut cross_project = read;
        cross_project.scope.project_id = "another-project".into();
        assert_eq!(registry.authorize(&request, &cross_project).err(), Some(AiContractError::ToolScopeMismatch));
    }

    #[test]
    fn user_requested_capability_is_not_authority_without_trusted_grant() {
        let registry = AiToolRegistry::standard();
        let raw = request_with_capabilities(&[AiCapability::ReadPointCatalog]);
        let ungranted = AiAuthorizedRequest::from_trusted_gateway(raw.clone(), BTreeSet::new()).unwrap();
        let invocation = AiToolInvocation { tool_id: AiToolId::ReadPointCatalog, scope: scope() };
        assert_eq!(
            registry.authorize(&ungranted, &invocation).err(),
            Some(AiContractError::CapabilityNotRequested)
        );

        let forged_grant = [AiCapability::ProposeNetworkConfiguration].into_iter().collect();
        assert_eq!(
            AiAuthorizedRequest::from_trusted_gateway(raw, forged_grant).err(),
            Some(AiContractError::CapabilityGrantExceedsRequest)
        );
    }

    #[test]
    fn ai_tool_registry_requires_application_scope_for_fbd_proposals() {
        let registry = AiToolRegistry::standard();
        let request = authorized_request_with_capabilities(&[AiCapability::ProposeFbdGraphChange]);
        let mut raw = request.request.clone();
        raw.scope.application_id = None;
        raw.scope.expected_application_revision = None;
        let request = AiAuthorizedRequest::from_trusted_gateway(raw, [AiCapability::ProposeFbdGraphChange].into_iter().collect()).unwrap();
        let invocation = AiToolInvocation { tool_id: AiToolId::ProposeFbdGraphChange, scope: request.scope().clone() };
        assert_eq!(registry.authorize(&request, &invocation).err(), Some(AiContractError::ToolRequiresApplicationScope));
    }

    #[test]
    fn model_proposal_must_stay_inside_authenticated_request_envelope() {
        let registry = crate::standard_logic_block_registry().expect("registry");
        let request = authorized_request_with_capabilities(&[AiCapability::ProposeNetworkConfiguration]);
        let change_set = proposed_change_set(AiProposedOperation::NetworkConfiguration {
            interface_id: "eth0".into(),
            expected_interface_revision: 2,
            address: Some("192.0.2.10".into()),
            prefix_length: Some(24),
            gateway: None,
        });
        assert_eq!(change_set.validate_model_proposal(&request, &registry), Ok(()));

        let read_only_request = authorized_request_with_capabilities(&[AiCapability::ReadNetworkInventory]);
        assert_eq!(
            change_set.validate_model_proposal(&read_only_request, &registry),
            Err(AiContractError::CapabilityNotRequested)
        );
    }

    #[test]
    fn model_cannot_claim_approval_application_or_integrity_hash() {
        let registry = crate::standard_logic_block_registry().expect("registry");
        let request = authorized_request_with_capabilities(&[AiCapability::ProposeDocumentDraft]);
        let operation = AiProposedOperation::DocumentDraft {
            document_id: "doc-1".into(),
            draft_text: "Draft".into(),
        };

        let mut approved = proposed_change_set(operation.clone());
        approved.state = AiChangeSetState::Approved;
        assert_eq!(
            approved.validate_model_proposal(&request, &registry),
            Err(AiContractError::ModelControlledLifecycle)
        );

        let mut applied = proposed_change_set(operation.clone());
        applied.state = AiChangeSetState::Applied;
        assert_eq!(
            applied.validate_model_proposal(&request, &registry),
            Err(AiContractError::ModelControlledLifecycle)
        );

        let mut forged_hash = proposed_change_set(operation);
        forged_hash.content_sha256 = Some("a".repeat(64));
        assert_eq!(
            forged_hash.validate_model_proposal(&request, &registry),
            Err(AiContractError::ModelSuppliedIntegrityHash)
        );
    }

    #[test]
    fn model_proposal_must_match_request_id_and_exact_revision_scope() {
        let registry = crate::standard_logic_block_registry().expect("registry");
        let request = request_with_capabilities(&[AiCapability::ProposeDocumentDraft]);
        let operation = AiProposedOperation::DocumentDraft {
            document_id: "doc-1".into(),
            draft_text: "Draft".into(),
        };

        let mut wrong_request = proposed_change_set(operation.clone());
        wrong_request.request_id = "another-request".into();
        assert_eq!(
            wrong_request.validate_model_proposal(&request, &registry),
            Err(AiContractError::RequestBindingMismatch)
        );

        let mut wrong_revision = proposed_change_set(operation);
        wrong_revision.scope.expected_project_revision += 1;
        assert_eq!(
            wrong_revision.validate_model_proposal(&request, &registry),
            Err(AiContractError::RequestBindingMismatch)
        );
    }

    fn sample_project() -> SystemProject {
        SystemProject {
            id: "project-1".into(),
            name: "Test Project".into(),
            revision: 3,
            applications: vec![Application {
                id: "app-1".into(),
                name: "SCADA".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::ScadaHost {
                    host_id: "host-1".into(),
                },
                revision: 7,
                graph: FbdGraph::default(),
                pages: vec![],
            }],
        }
    }

    #[test]
    fn project_context_is_read_only_and_pinned_to_exact_revisions() {
        let context = build_project_context(&sample_project(), &scope()).expect("context");
        assert_eq!(context.project_revision, 3);
        assert_eq!(context.applications.len(), 1);
        assert_eq!(context.applications[0].revision, 7);
        assert_eq!(context.evidence[0].source_kind, AiEvidenceKind::Project);
        assert_eq!(context.evidence[1].source_kind, AiEvidenceKind::Application);
    }

    #[test]
    fn project_context_rejects_stale_project_or_application_revision() {
        let project = sample_project();
        let mut stale_project = scope();
        stale_project.expected_project_revision = 2;
        assert!(matches!(
            build_project_context(&project, &stale_project),
            Err(AiContextError::ProjectRevisionMismatch { .. })
        ));
        let mut stale_app = scope();
        stale_app.expected_application_revision = Some(6);
        assert!(matches!(
            build_project_context(&project, &stale_app),
            Err(AiContextError::ApplicationRevisionMismatch { .. })
        ));
    }

    #[test]
    fn project_context_enforces_target_scope_and_rejects_unverifiable_station_scope() {
        let project = sample_project();
        let mut wrong_target = scope();
        wrong_target.target_id = Some("other-host".into());
        assert!(matches!(
            build_project_context(&project, &wrong_target),
            Err(AiContextError::TargetMismatch(_))
        ));

        let mut station_scope = scope();
        station_scope.station_id = Some("station-1".into());
        assert_eq!(
            build_project_context(&project, &station_scope),
            Err(AiContextError::StationNotFound("station-1".into()))
        );

        let mut matching_target = scope();
        matching_target.target_id = Some("host-1".into());
        assert_eq!(
            build_project_context(&project, &matching_target)
                .unwrap()
                .applications
                .len(),
            1
        );
    }

    #[test]
    fn project_context_resolves_only_the_explicitly_bound_station_application() {
        let mut project = sample_project();
        project.applications[0].kind = ApplicationKind::Controller;
        project.applications[0].target = ExecutionTarget::ControllerStation {
            controller_id: "controller-ahu-01".into(),
            station_id: "station-ahu-01".into(),
        };

        let mut station_scope = scope();
        station_scope.station_id = Some("station-ahu-01".into());
        station_scope.target_id = Some("controller-ahu-01".into());
        let context = build_project_context(&project, &station_scope).unwrap();
        assert_eq!(context.applications.len(), 1);
        assert_eq!(context.applications[0].application_id, "app-1");

        station_scope.station_id = Some("station-other".into());
        assert_eq!(
            build_project_context(&project, &station_scope),
            Err(AiContextError::StationNotFound("station-other".into()))
        );
    }

    #[test]
    fn durable_store_context_loader_reads_only_the_requested_revision() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("avic-ai-context-{}-{unique}", std::process::id()));
        let store = DurableProjectStore::open(&root).expect("open store");
        let project = sample_project();
        let registry = crate::standard_logic_block_registry().expect("registry");
        store
            .create(project, "test-engineer", &registry)
            .expect("create project");
        let context = load_project_context(&store, &scope(), &registry).expect("load context");
        assert_eq!(context.project_id, "project-1");
        assert_eq!(context.project_revision, 3);
        assert_eq!(context.applications[0].application_id, "app-1");
        drop(store);
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn project_context_rejects_unknown_application_and_has_no_network_or_secret_fields() {
        let project = sample_project();
        let mut unknown = scope();
        unknown.application_id = Some("missing-app".into());
        unknown.expected_application_revision = Some(1);
        assert!(matches!(
            build_project_context(&project, &unknown),
            Err(AiContextError::ApplicationNotFound(_))
        ));
        let context = build_project_context(&project, &scope()).expect("context");
        let json = serde_json::to_string(&context).expect("serialize");
        assert!(!json.contains("network_interfaces"));
        assert!(!json.contains("credentials"));
    }

    #[test]
    fn approval_is_bound_to_change_set_hash_and_revisions() {
        let approval = AiApproval {
            change_set_id: "changes-1".into(),
            content_sha256: "a".repeat(64),
            approving_principal: "engineer-1".into(),
            expected_project_revision: 3,
            expected_application_revision: Some(7),
            approval_reason: "Reviewed preview".into(),
        };
        assert_eq!(approval.validate(), Ok(()));
    }

    #[test]
    fn unknown_json_fields_are_rejected() {
        let json = r#"{"schema_version":1,"request_id":"r1","authenticated_principal":"u1","scope":{"project_id":"p1","expected_project_revision":1,"application_id":null,"expected_application_revision":null,"station_id":null,"target_id":null},"user_intent":"help","requested_capabilities":[],"untrusted_extra":"x"}"#;
        assert!(serde_json::from_str::<AiRequest>(json).is_err());
    }
}

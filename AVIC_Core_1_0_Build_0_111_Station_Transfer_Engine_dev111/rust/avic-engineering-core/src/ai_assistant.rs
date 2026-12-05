//! Provider-neutral contracts for the AVIC engineering AI boundary.
//!
//! These are proposal and authorization contracts only. They do not execute
//! tools, mutate projects, access workers, or issue runtime commands.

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
        if self.application_id.as_deref().is_some_and(|id| !valid_id(id))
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
            || self.excerpt.as_deref().is_some_and(|value| value.len() > MAX_AI_TEXT_BYTES)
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
        graph: crate::FbdGraph,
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
            Self::NetworkDiagnostic { interface_id, diagnostic } => {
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
            Self::DocumentDraft { document_id, draft_text } => {
                if !valid_id(document_id) || !bounded_text(draft_text, MAX_AI_TEXT_BYTES) {
                    return Err(AiContractError::InvalidOperation);
                }
            }
        }
        Ok(())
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
            || !self.content_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            || self.expected_project_revision == 0
            || self.expected_application_revision == Some(0)
            || !bounded_text(&self.approval_reason, 2048)
        {
            return Err(AiContractError::InvalidApproval);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AiContractError {
    InvalidScope,
    InvalidRequest,
    InvalidEvidence,
    InvalidOperation,
    InvalidChangeSet,
    InvalidApproval,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> AiRequestScope {
        AiRequestScope {
            project_id: "project-1".into(),
            expected_project_revision: 3,
            application_id: Some("app-1".into()),
            expected_application_revision: Some(7),
            station_id: Some("station-1".into()),
            target_id: Some("controller-1".into()),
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
        assert_eq!(change_set.validate(), Err(AiContractError::InvalidChangeSet));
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
        assert_eq!(invalid_prefix.validate(), Err(AiContractError::InvalidOperation));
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
        assert_eq!(invalid_address.validate(), Err(AiContractError::InvalidOperation));

        let mixed_family = AiProposedOperation::NetworkConfiguration {
            interface_id: "eth0".into(),
            expected_interface_revision: 2,
            address: Some("192.0.2.10".into()),
            prefix_length: Some(24),
            gateway: Some("2001:db8::1".into()),
        };
        assert_eq!(mixed_family.validate(), Err(AiContractError::InvalidOperation));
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

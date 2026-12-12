//! Canonical project/application/page/template model owned by AVIC Engineering Core.
//!
//! This module is an in-memory contract foundation. Persistence, signed artifact
//! encoding, UI APIs and Runtime activation are separate integration stages.
//! A template instance deliberately contains no physical point bindings.

use crate::{BlockTypeRegistry, FbdGraph, GraphValidationError, PortDirection, PortType};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const PROJECT_MODEL_SCHEMA_VERSION: u16 = 2;
pub const MIN_SUPPORTED_PROJECT_MODEL_SCHEMA_VERSION: u16 = 1;
pub const MAX_PROJECT_ID_BYTES: usize = 128;

pub const MAX_PROJECT_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectDocument {
    pub schema_version: u16,
    pub project: SystemProject,
}

/// Encode only a structurally and semantically valid project. Struct field
/// order and vector order are stable; callers sign the exact returned bytes.
pub fn encode_project_document(
    project: &SystemProject,
    registry: &BlockTypeRegistry,
) -> Result<Vec<u8>, ProjectModelError> {
    validate_system_project(project, registry)?;
    let document = ProjectDocument {
        schema_version: PROJECT_MODEL_SCHEMA_VERSION,
        project: project.clone(),
    };
    let bytes = serde_json::to_vec(&document)
        .map_err(|error| ProjectModelError::Serialization(error.to_string()))?;
    if bytes.len() > MAX_PROJECT_DOCUMENT_BYTES {
        return Err(ProjectModelError::DocumentTooLarge);
    }
    Ok(bytes)
}

/// Parse untrusted engineering data with strict schema and graph-structure validation.
/// This codec does not authenticate or activate a Station Execution Artifact.
pub fn decode_project_document(
    bytes: &[u8],
    registry: &BlockTypeRegistry,
) -> Result<SystemProject, ProjectModelError> {
    if bytes.len() > MAX_PROJECT_DOCUMENT_BYTES {
        return Err(ProjectModelError::DocumentTooLarge);
    }
    let document: ProjectDocument = serde_json::from_slice(bytes)
        .map_err(|error| ProjectModelError::Serialization(error.to_string()))?;
    if !(MIN_SUPPORTED_PROJECT_MODEL_SCHEMA_VERSION..=PROJECT_MODEL_SCHEMA_VERSION)
        .contains(&document.schema_version)
    {
        return Err(ProjectModelError::UnsupportedDocumentSchema(
            document.schema_version,
        ));
    }
    validate_system_project(&document.project, registry)?;
    Ok(document.project)
}

fn valid_model_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PROJECT_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub enum ApplicationKind {
    Scada,
    Controller,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub enum ExecutionTarget {
    ScadaHost {
        host_id: String,
    },
    /// Legacy controller target without a verified Station identity.
    /// Retained for project compatibility; it cannot satisfy a Station-scoped AI request.
    Controller {
        controller_id: String,
    },
    /// Explicit deployment binding for one controller application and its Station Runtime.
    ControllerStation {
        controller_id: String,
        station_id: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FbdPage {
    pub id: String,
    pub label: String,
    pub order: u32,
    /// Presentation membership only. The executable graph remains station-wide.
    pub block_ids: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Application {
    pub id: String,
    pub name: String,
    pub kind: ApplicationKind,
    pub target: ExecutionTarget,
    pub revision: u64,
    pub graph: FbdGraph,
    pub pages: Vec<FbdPage>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SystemProject {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub applications: Vec<Application>,
}

/// Preconditions supplied by an editor when it begins a save operation.
/// An application-scoped write must include the revision observed for that app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectWritePrecondition {
    pub project_id: String,
    pub expected_project_revision: u64,
    pub application: Option<ApplicationWritePrecondition>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplicationWritePrecondition {
    pub application_id: String,
    pub expected_revision: u64,
}

/// Validate a proposed next snapshot against the snapshot the editor read.
/// The Project Store must perform this check and its durable write atomically
/// (compare-and-swap); calling this function alone is not a concurrency lock.
pub fn validate_project_write(
    current: &SystemProject,
    proposed: &SystemProject,
    precondition: &ProjectWritePrecondition,
    registry: &BlockTypeRegistry,
) -> Result<(), ProjectModelError> {
    if precondition.project_id != current.id || proposed.id != current.id {
        return Err(ProjectModelError::ProjectIdentityChanged);
    }
    if precondition.expected_project_revision != current.revision {
        return Err(ProjectModelError::StaleProjectRevision {
            expected: precondition.expected_project_revision,
            actual: current.revision,
        });
    }
    let next_revision = current
        .revision
        .checked_add(1)
        .ok_or(ProjectModelError::ProjectRevisionExhausted)?;
    if proposed.revision != next_revision {
        return Err(ProjectModelError::InvalidNextProjectRevision {
            expected: next_revision,
            actual: proposed.revision,
        });
    }

    if let Some(application_precondition) = &precondition.application {
        let current_app = current
            .applications
            .iter()
            .find(|app| app.id == application_precondition.application_id)
            .ok_or_else(|| {
                ProjectModelError::UnknownWriteApplication(
                    application_precondition.application_id.clone(),
                )
            })?;
        if current_app.revision != application_precondition.expected_revision {
            return Err(ProjectModelError::StaleApplicationRevision {
                application_id: current_app.id.clone(),
                expected: application_precondition.expected_revision,
                actual: current_app.revision,
            });
        }
        let proposed_app = proposed
            .applications
            .iter()
            .find(|app| app.id == application_precondition.application_id)
            .ok_or_else(|| {
                ProjectModelError::WriteApplicationRemoved(
                    application_precondition.application_id.clone(),
                )
            })?;
        let expected_app_revision = current_app.revision.checked_add(1).ok_or_else(|| {
            ProjectModelError::ApplicationRevisionExhausted(current_app.id.clone())
        })?;
        if proposed_app.revision != expected_app_revision {
            return Err(ProjectModelError::InvalidNextApplicationRevision {
                application_id: current_app.id.clone(),
                expected: expected_app_revision,
                actual: proposed_app.revision,
            });
        }
        if current.applications.len() != proposed.applications.len()
            || current.applications.iter().any(|old| {
                old.id != application_precondition.application_id
                    && proposed.applications.iter().find(|new| new.id == old.id) != Some(old)
            })
            || proposed.applications.iter().any(|new| {
                new.id != application_precondition.application_id
                    && !current.applications.iter().any(|old| old.id == new.id)
            })
        {
            return Err(ProjectModelError::ApplicationScopedWriteChangedOtherApplications);
        }
    }

    validate_system_project(proposed, registry)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectModelError {
    InvalidProjectId,
    InvalidProjectName,
    InvalidProjectRevision,
    ProjectIdentityChanged,
    StaleProjectRevision {
        expected: u64,
        actual: u64,
    },
    ProjectRevisionExhausted,
    InvalidNextProjectRevision {
        expected: u64,
        actual: u64,
    },
    UnknownWriteApplication(String),
    WriteApplicationRemoved(String),
    StaleApplicationRevision {
        application_id: String,
        expected: u64,
        actual: u64,
    },
    ApplicationRevisionExhausted(String),
    InvalidNextApplicationRevision {
        application_id: String,
        expected: u64,
        actual: u64,
    },
    ApplicationScopedWriteChangedOtherApplications,
    InvalidApplicationId(String),
    InvalidApplicationName(String),
    InvalidApplicationRevision(String),
    ApplicationTargetKindMismatch(String),
    DuplicateApplicationId(String),
    DuplicateControllerTarget(String),
    DuplicateStationTarget(String),
    Graph {
        application_id: String,
        reason: GraphValidationError,
    },
    InvalidPageId(String),
    DuplicatePageId(String),
    InvalidPageLabel(String),
    DuplicatePageOrder(u32),
    PageReferencesUnknownBlock {
        page_id: String,
        block_id: String,
    },
    BlockAssignedToMultiplePages(String),
    BlockNotAssignedToPage(String),
    InvalidTemplateId,
    InvalidTemplateRevision,
    InvalidTemplatePortId(String),
    DuplicateTemplatePortId(String),
    TemplatePortBlockMissing(String),
    TemplatePortDescriptorMissing {
        block_id: String,
        port_id: String,
    },
    TemplatePortDirectionMismatch(String),
    Serialization(String),
    DocumentTooLarge,
    UnsupportedDocumentSchema(u16),
    MissingRemap(String),
    UnexpectedRemapKey(String),
    InvalidRemappedId(String),
    DuplicateRemappedId(String),
}

fn validate_pages(graph: &FbdGraph, pages: &[FbdPage]) -> Result<(), ProjectModelError> {
    let graph_blocks: BTreeSet<&str> = graph.blocks.iter().map(|block| block.id.as_str()).collect();
    let mut page_ids = BTreeSet::new();
    let mut page_orders = BTreeSet::new();
    let mut assigned_blocks = BTreeSet::new();

    for page in pages {
        if !valid_model_id(&page.id) {
            return Err(ProjectModelError::InvalidPageId(page.id.clone()));
        }
        if !page_ids.insert(page.id.as_str()) {
            return Err(ProjectModelError::DuplicatePageId(page.id.clone()));
        }
        if page.label.trim().is_empty() {
            return Err(ProjectModelError::InvalidPageLabel(page.id.clone()));
        }
        if !page_orders.insert(page.order) {
            return Err(ProjectModelError::DuplicatePageOrder(page.order));
        }
        for block_id in &page.block_ids {
            if !graph_blocks.contains(block_id.as_str()) {
                return Err(ProjectModelError::PageReferencesUnknownBlock {
                    page_id: page.id.clone(),
                    block_id: block_id.clone(),
                });
            }
            if !assigned_blocks.insert(block_id.as_str()) {
                return Err(ProjectModelError::BlockAssignedToMultiplePages(
                    block_id.clone(),
                ));
            }
        }
    }

    for block in &graph.blocks {
        if !assigned_blocks.contains(block.id.as_str()) {
            return Err(ProjectModelError::BlockNotAssignedToPage(block.id.clone()));
        }
    }
    Ok(())
}

/// Validate the System Project structure and each application's graph shape
/// against the exact versioned block registry. Required inputs may remain open
/// while engineering and be satisfied by Station Point bindings; compilation
/// validates the aggregate Project + Station + Binding snapshot.
pub fn validate_system_project(
    project: &SystemProject,
    registry: &BlockTypeRegistry,
) -> Result<(), ProjectModelError> {
    if !valid_model_id(&project.id) {
        return Err(ProjectModelError::InvalidProjectId);
    }
    if project.name.trim().is_empty() {
        return Err(ProjectModelError::InvalidProjectName);
    }
    if project.revision == 0 {
        return Err(ProjectModelError::InvalidProjectRevision);
    }

    let mut application_ids = BTreeSet::new();
    let mut controller_targets = BTreeSet::new();
    let mut station_targets = BTreeSet::new();

    for application in &project.applications {
        if !valid_model_id(&application.id) {
            return Err(ProjectModelError::InvalidApplicationId(
                application.id.clone(),
            ));
        }
        if application.name.trim().is_empty() {
            return Err(ProjectModelError::InvalidApplicationName(
                application.id.clone(),
            ));
        }
        if application.revision == 0 {
            return Err(ProjectModelError::InvalidApplicationRevision(
                application.id.clone(),
            ));
        }
        if !application_ids.insert(application.id.as_str()) {
            return Err(ProjectModelError::DuplicateApplicationId(
                application.id.clone(),
            ));
        }

        match (&application.kind, &application.target) {
            (ApplicationKind::Scada, ExecutionTarget::ScadaHost { host_id }) => {
                if !valid_model_id(host_id) {
                    return Err(ProjectModelError::ApplicationTargetKindMismatch(
                        application.id.clone(),
                    ));
                }
            }
            (ApplicationKind::Controller, ExecutionTarget::Controller { controller_id }) => {
                if !valid_model_id(controller_id) {
                    return Err(ProjectModelError::ApplicationTargetKindMismatch(
                        application.id.clone(),
                    ));
                }
                if !controller_targets.insert(controller_id.as_str()) {
                    return Err(ProjectModelError::DuplicateControllerTarget(
                        controller_id.clone(),
                    ));
                }
            }
            (
                ApplicationKind::Controller,
                ExecutionTarget::ControllerStation {
                    controller_id,
                    station_id,
                },
            ) => {
                if !valid_model_id(controller_id) || !valid_model_id(station_id) {
                    return Err(ProjectModelError::ApplicationTargetKindMismatch(
                        application.id.clone(),
                    ));
                }
                if !controller_targets.insert(controller_id.as_str()) {
                    return Err(ProjectModelError::DuplicateControllerTarget(
                        controller_id.clone(),
                    ));
                }
                if !station_targets.insert(station_id.as_str()) {
                    return Err(ProjectModelError::DuplicateStationTarget(
                        station_id.clone(),
                    ));
                }
            }
            _ => {
                return Err(ProjectModelError::ApplicationTargetKindMismatch(
                    application.id.clone(),
                ))
            }
        }

        registry
            .validate_graph_structure(&application.graph)
            .map_err(|reason| ProjectModelError::Graph {
                application_id: application.id.clone(),
                reason,
            })?;
        validate_pages(&application.graph, &application.pages)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TemplateExternalPort {
    pub id: String,
    pub block_id: String,
    pub port_id: String,
    pub direction: PortDirection,
    pub value_type: PortType,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FbdTemplate {
    pub id: String,
    pub revision: u64,
    pub graph: FbdGraph,
    pub pages: Vec<FbdPage>,
    pub external_ports: Vec<TemplateExternalPort>,
}

/// The caller supplies fresh IDs from the Engineering API's ID allocator.
/// The core verifies complete coverage and uniqueness; it never guesses IDs.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TemplateIdRemap {
    pub page_ids: BTreeMap<String, String>,
    pub block_ids: BTreeMap<String, String>,
    pub connection_ids: BTreeMap<String, String>,
    pub external_port_ids: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TemplateInstance {
    pub source_template_id: String,
    pub source_template_revision: u64,
    pub graph: FbdGraph,
    pub pages: Vec<FbdPage>,
    /// These ports remain unresolved until the engineer binds new equipment.
    pub external_ports: Vec<TemplateExternalPort>,
}

fn mapped_id(map: &BTreeMap<String, String>, old_id: &str) -> Result<String, ProjectModelError> {
    let new_id = map
        .get(old_id)
        .ok_or_else(|| ProjectModelError::MissingRemap(old_id.to_owned()))?;
    if !valid_model_id(new_id) {
        return Err(ProjectModelError::InvalidRemappedId(new_id.clone()));
    }
    Ok(new_id.clone())
}

fn validate_remap_domain(
    originals: impl Iterator<Item = String>,
    map: &BTreeMap<String, String>,
) -> Result<(), ProjectModelError> {
    let originals: BTreeSet<String> = originals.collect();
    let mapped_keys: BTreeSet<String> = map.keys().cloned().collect();
    if let Some(missing) = originals.difference(&mapped_keys).next() {
        return Err(ProjectModelError::MissingRemap(missing.clone()));
    }
    if let Some(unexpected) = mapped_keys.difference(&originals).next() {
        return Err(ProjectModelError::UnexpectedRemapKey(unexpected.clone()));
    }
    let mut targets = BTreeSet::new();
    for target in map.values() {
        if !valid_model_id(target) {
            return Err(ProjectModelError::InvalidRemappedId(target.clone()));
        }
        if !targets.insert(target.as_str()) {
            return Err(ProjectModelError::DuplicateRemappedId(target.clone()));
        }
    }
    Ok(())
}

impl FbdTemplate {
    pub fn validate(&self, registry: &BlockTypeRegistry) -> Result<(), ProjectModelError> {
        if !valid_model_id(&self.id) {
            return Err(ProjectModelError::InvalidTemplateId);
        }
        if self.revision == 0 {
            return Err(ProjectModelError::InvalidTemplateRevision);
        }
        registry
            .validate_graph(&self.graph)
            .map_err(|reason| ProjectModelError::Graph {
                application_id: format!("template:{}", self.id),
                reason,
            })?;
        validate_pages(&self.graph, &self.pages)?;

        let blocks: BTreeMap<&str, _> = self
            .graph
            .blocks
            .iter()
            .map(|block| (block.id.as_str(), block))
            .collect();
        let mut port_ids = BTreeSet::new();
        for external in &self.external_ports {
            if !valid_model_id(&external.id) {
                return Err(ProjectModelError::InvalidTemplatePortId(
                    external.id.clone(),
                ));
            }
            if !port_ids.insert(external.id.as_str()) {
                return Err(ProjectModelError::DuplicateTemplatePortId(
                    external.id.clone(),
                ));
            }
            let block = blocks.get(external.block_id.as_str()).ok_or_else(|| {
                ProjectModelError::TemplatePortBlockMissing(external.block_id.clone())
            })?;
            let descriptor = registry
                .get(&block.type_id, block.type_version)
                .expect("graph validation resolved block type");
            let port = descriptor
                .ports
                .iter()
                .find(|port| port.id == external.port_id)
                .ok_or_else(|| ProjectModelError::TemplatePortDescriptorMissing {
                    block_id: external.block_id.clone(),
                    port_id: external.port_id.clone(),
                })?;
            if port.direction != external.direction || port.value_type != external.value_type {
                return Err(ProjectModelError::TemplatePortDirectionMismatch(
                    external.id.clone(),
                ));
            }
        }
        Ok(())
    }

    /// Create a detached copy with all internal identities remapped. Physical
    /// point IDs, device addresses, credentials and deployment IDs are absent
    /// by construction and must be bound separately by the new application.
    pub fn instantiate(
        &self,
        registry: &BlockTypeRegistry,
        remap: &TemplateIdRemap,
    ) -> Result<TemplateInstance, ProjectModelError> {
        self.validate(registry)?;

        validate_remap_domain(
            self.pages.iter().map(|page| page.id.clone()),
            &remap.page_ids,
        )?;
        validate_remap_domain(
            self.graph.blocks.iter().map(|block| block.id.clone()),
            &remap.block_ids,
        )?;
        validate_remap_domain(
            self.graph
                .connections
                .iter()
                .map(|connection| connection.id.clone()),
            &remap.connection_ids,
        )?;
        validate_remap_domain(
            self.external_ports.iter().map(|port| port.id.clone()),
            &remap.external_port_ids,
        )?;

        let graph = FbdGraph {
            blocks: self
                .graph
                .blocks
                .iter()
                .map(|block| {
                    Ok(crate::GraphBlock {
                        id: mapped_id(&remap.block_ids, &block.id)?,
                        type_id: block.type_id.clone(),
                        type_version: block.type_version,
                    })
                })
                .collect::<Result<Vec<_>, ProjectModelError>>()?,
            connections: self
                .graph
                .connections
                .iter()
                .map(|connection| {
                    Ok(crate::GraphConnection {
                        id: mapped_id(&remap.connection_ids, &connection.id)?,
                        source_block_id: mapped_id(&remap.block_ids, &connection.source_block_id)?,
                        source_port_id: connection.source_port_id.clone(),
                        target_block_id: mapped_id(&remap.block_ids, &connection.target_block_id)?,
                        target_port_id: connection.target_port_id.clone(),
                    })
                })
                .collect::<Result<Vec<_>, ProjectModelError>>()?,
        };

        let pages = self
            .pages
            .iter()
            .map(|page| {
                Ok(FbdPage {
                    id: mapped_id(&remap.page_ids, &page.id)?,
                    label: page.label.clone(),
                    order: page.order,
                    block_ids: page
                        .block_ids
                        .iter()
                        .map(|block_id| mapped_id(&remap.block_ids, block_id))
                        .collect::<Result<Vec<_>, ProjectModelError>>()?,
                })
            })
            .collect::<Result<Vec<_>, ProjectModelError>>()?;

        let external_ports = self
            .external_ports
            .iter()
            .map(|port| {
                Ok(TemplateExternalPort {
                    id: mapped_id(&remap.external_port_ids, &port.id)?,
                    block_id: mapped_id(&remap.block_ids, &port.block_id)?,
                    port_id: port.port_id.clone(),
                    direction: port.direction,
                    value_type: port.value_type.clone(),
                })
            })
            .collect::<Result<Vec<_>, ProjectModelError>>()?;

        Ok(TemplateInstance {
            source_template_id: self.id.clone(),
            source_template_revision: self.revision,
            graph,
            pages,
            external_ports,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        standard_logic_block_registry, BlockTypeDescriptor, GraphBlock, GraphConnection,
        PortDescriptor, ScalarType, Unit,
    };

    fn fixture_template() -> (BlockTypeRegistry, FbdTemplate) {
        let mut registry = standard_logic_block_registry().unwrap();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.bool_source".into(),
                version: 1,
                stateful: false,
                ports: vec![PortDescriptor {
                    id: "OUT".into(),
                    direction: PortDirection::Output,
                    value_type: PortType {
                        scalar: ScalarType::Bool,
                        unit: Unit::None,
                    },
                    cardinality: None,
                }],
            })
            .unwrap();

        let template = FbdTemplate {
            id: "template-ahu".into(),
            revision: 3,
            graph: FbdGraph {
                blocks: vec![
                    GraphBlock {
                        id: "source".into(),
                        type_id: "avic.test.bool_source".into(),
                        type_version: 1,
                    },
                    GraphBlock {
                        id: "not".into(),
                        type_id: "avic.logic.not".into(),
                        type_version: 1,
                    },
                ],
                connections: vec![GraphConnection {
                    id: "source-not".into(),
                    source_block_id: "source".into(),
                    source_port_id: "OUT".into(),
                    target_block_id: "not".into(),
                    target_port_id: "IN".into(),
                }],
            },
            pages: vec![
                FbdPage {
                    id: "page-inputs".into(),
                    label: "Inputs".into(),
                    order: 0,
                    block_ids: vec!["source".into()],
                },
                FbdPage {
                    id: "page-logic".into(),
                    label: "Logic".into(),
                    order: 1,
                    block_ids: vec!["not".into()],
                },
            ],
            external_ports: vec![TemplateExternalPort {
                id: "supply-enable".into(),
                block_id: "source".into(),
                port_id: "OUT".into(),
                direction: PortDirection::Output,
                value_type: PortType {
                    scalar: ScalarType::Bool,
                    unit: Unit::None,
                },
            }],
        };
        (registry, template)
    }

    fn remap() -> TemplateIdRemap {
        TemplateIdRemap {
            page_ids: BTreeMap::from([
                ("page-inputs".into(), "new-page-inputs".into()),
                ("page-logic".into(), "new-page-logic".into()),
            ]),
            block_ids: BTreeMap::from([
                ("source".into(), "new-source".into()),
                ("not".into(), "new-not".into()),
            ]),
            connection_ids: BTreeMap::from([("source-not".into(), "new-source-not".into())]),
            external_port_ids: BTreeMap::from([(
                "supply-enable".into(),
                "new-supply-enable".into(),
            )]),
        }
    }

    #[test]
    fn project_document_schema_v2_encodes_and_reads_legacy_v1() {
        let registry = standard_logic_block_registry().unwrap();
        let mut project = SystemProject {
            id: "site-schema".into(),
            name: "Schema Compatibility".into(),
            revision: 1,
            applications: vec![Application {
                id: "legacy-controller-app".into(),
                name: "Legacy Controller".into(),
                kind: ApplicationKind::Controller,
                target: ExecutionTarget::Controller {
                    controller_id: "controller-legacy".into(),
                },
                revision: 1,
                graph: FbdGraph::default(),
                pages: vec![],
            }],
        };
        let v2 = encode_project_document(&project, &registry).unwrap();
        let encoded: serde_json::Value = serde_json::from_slice(&v2).unwrap();
        assert_eq!(
            encoded["schema_version"],
            serde_json::Value::from(PROJECT_MODEL_SCHEMA_VERSION)
        );

        let mut legacy_v1 = encoded;
        legacy_v1["schema_version"] =
            serde_json::Value::from(MIN_SUPPORTED_PROJECT_MODEL_SCHEMA_VERSION);
        let legacy_bytes = serde_json::to_vec(&legacy_v1).unwrap();
        let decoded = decode_project_document(&legacy_bytes, &registry).unwrap();
        assert_eq!(decoded, project);

        project.applications[0].target = ExecutionTarget::ControllerStation {
            controller_id: "controller-new".into(),
            station_id: "station-new".into(),
        };
        let current = encode_project_document(&project, &registry).unwrap();
        assert_eq!(
            decode_project_document(&current, &registry).unwrap(),
            project
        );
    }

    #[test]
    fn project_requires_unique_controller_application_ownership() {
        let (registry, template) = fixture_template();
        let app = |id: &str| Application {
            id: id.into(),
            name: id.into(),
            kind: ApplicationKind::Controller,
            target: ExecutionTarget::Controller {
                controller_id: "ahu-controller".into(),
            },
            revision: 1,
            graph: template.graph.clone(),
            pages: template.pages.clone(),
        };
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![app("ahu-app-a"), app("ahu-app-b")],
        };
        assert_eq!(
            validate_system_project(&project, &registry),
            Err(ProjectModelError::DuplicateControllerTarget(
                "ahu-controller".into()
            ))
        );
    }

    #[test]
    fn controller_application_can_bind_one_explicit_station_identity() {
        let (registry, template) = fixture_template();
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![Application {
                id: "controller-app".into(),
                name: "AHU Controller".into(),
                kind: ApplicationKind::Controller,
                target: ExecutionTarget::ControllerStation {
                    controller_id: "controller-a".into(),
                    station_id: "station-ahu-01".into(),
                },
                revision: 1,
                graph: template.graph,
                pages: template.pages,
            }],
        };
        assert_eq!(validate_system_project(&project, &registry), Ok(()));
    }

    #[test]
    fn project_rejects_duplicate_station_runtime_ownership() {
        let (registry, template) = fixture_template();
        let make_app = |id: &str, controller_id: &str| Application {
            id: id.into(),
            name: id.into(),
            kind: ApplicationKind::Controller,
            target: ExecutionTarget::ControllerStation {
                controller_id: controller_id.into(),
                station_id: "station-shared".into(),
            },
            revision: 1,
            graph: template.graph.clone(),
            pages: template.pages.clone(),
        };
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![
                make_app("controller-app-a", "controller-a"),
                make_app("controller-app-b", "controller-b"),
            ],
        };
        assert_eq!(
            validate_system_project(&project, &registry),
            Err(ProjectModelError::DuplicateStationTarget(
                "station-shared".into()
            ))
        );
    }

    #[test]
    fn project_rejects_application_kind_target_mismatch() {
        let (registry, template) = fixture_template();
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![Application {
                id: "scada-app".into(),
                name: "SCADA".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::Controller {
                    controller_id: "controller-a".into(),
                },
                revision: 1,
                graph: template.graph,
                pages: template.pages,
            }],
        };
        assert!(matches!(
            validate_system_project(&project, &registry),
            Err(ProjectModelError::ApplicationTargetKindMismatch(_))
        ));
    }

    #[test]
    fn page_membership_is_unique_and_covers_every_graph_block() {
        let (registry, template) = fixture_template();
        let mut project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![Application {
                id: "controller-app".into(),
                name: "AHU".into(),
                kind: ApplicationKind::Controller,
                target: ExecutionTarget::Controller {
                    controller_id: "controller-a".into(),
                },
                revision: 1,
                graph: template.graph,
                pages: template.pages,
            }],
        };
        project.applications[0].pages[1]
            .block_ids
            .push("source".into());
        assert_eq!(
            validate_system_project(&project, &registry),
            Err(ProjectModelError::BlockAssignedToMultiplePages(
                "source".into()
            ))
        );
    }

    #[test]
    fn template_copy_remaps_all_internal_ids_and_preserves_cross_page_graph() {
        let (registry, template) = fixture_template();
        let instance = template.instantiate(&registry, &remap()).unwrap();
        assert_eq!(instance.source_template_id, "template-ahu");
        assert_eq!(instance.source_template_revision, 3);
        assert_eq!(
            instance
                .graph
                .blocks
                .iter()
                .map(|block| block.id.as_str())
                .collect::<Vec<_>>(),
            vec!["new-source", "new-not"]
        );
        assert_eq!(instance.graph.connections[0].id, "new-source-not");
        assert_eq!(instance.graph.connections[0].source_block_id, "new-source");
        assert_eq!(instance.graph.connections[0].target_block_id, "new-not");
        assert_eq!(instance.pages[0].block_ids, vec!["new-source"]);
        assert_eq!(instance.pages[1].block_ids, vec!["new-not"]);
        assert_eq!(instance.external_ports[0].id, "new-supply-enable");
        assert_eq!(instance.external_ports[0].block_id, "new-source");
        assert_eq!(instance.external_ports[0].port_id, "OUT");
    }

    #[test]
    fn template_copy_requires_complete_fresh_id_maps() {
        let (registry, template) = fixture_template();
        let mut incomplete = remap();
        incomplete.block_ids.remove("not");
        assert_eq!(
            template.instantiate(&registry, &incomplete),
            Err(ProjectModelError::MissingRemap("not".into()))
        );

        let mut duplicate = remap();
        duplicate
            .block_ids
            .insert("not".into(), "new-source".into());
        assert_eq!(
            template.instantiate(&registry, &duplicate),
            Err(ProjectModelError::DuplicateRemappedId("new-source".into()))
        );
    }

    #[test]
    fn template_copy_contains_no_physical_bindings_or_device_addresses() {
        let (registry, template) = fixture_template();
        let instance = template.instantiate(&registry, &remap()).unwrap();
        // The instance exposes only typed logical ports. Point/device binding
        // data is not part of the template-copy API and must be supplied later.
        assert_eq!(instance.external_ports.len(), 1);
        assert_eq!(
            instance.external_ports[0].value_type.scalar,
            ScalarType::Bool
        );
    }

    #[test]
    fn template_external_port_must_match_registered_block_port() {
        let (registry, mut template) = fixture_template();
        template.external_ports[0].port_id = "UNKNOWN".into();
        assert!(matches!(
            template.validate(&registry),
            Err(ProjectModelError::TemplatePortDescriptorMissing { .. })
        ));
    }

    #[test]
    fn empty_application_graph_can_have_no_pages() {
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
                    host_id: "windows-host".into(),
                },
                revision: 1,
                graph: FbdGraph::default(),
                pages: vec![],
            }],
        };
        assert_eq!(validate_system_project(&project, &registry), Ok(()));
    }

    fn revision_fixture() -> (BlockTypeRegistry, SystemProject) {
        let registry = standard_logic_block_registry().unwrap();
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 12,
            applications: vec![
                Application {
                    id: "scada-app".into(),
                    name: "SCADA".into(),
                    kind: ApplicationKind::Scada,
                    target: ExecutionTarget::ScadaHost {
                        host_id: "host-a".into(),
                    },
                    revision: 4,
                    graph: FbdGraph::default(),
                    pages: vec![],
                },
                Application {
                    id: "controller-app".into(),
                    name: "AHU".into(),
                    kind: ApplicationKind::Controller,
                    target: ExecutionTarget::Controller {
                        controller_id: "ctrl-a".into(),
                    },
                    revision: 7,
                    graph: FbdGraph::default(),
                    pages: vec![],
                },
            ],
        };
        (registry, project)
    }

    fn app_write_precondition() -> ProjectWritePrecondition {
        ProjectWritePrecondition {
            project_id: "site-a".into(),
            expected_project_revision: 12,
            application: Some(ApplicationWritePrecondition {
                application_id: "controller-app".into(),
                expected_revision: 7,
            }),
        }
    }

    #[test]
    fn project_write_accepts_exact_next_revision_and_target_application_update() {
        let (registry, current) = revision_fixture();
        let mut proposed = current.clone();
        proposed.revision = 13;
        proposed.applications[1].revision = 8;
        proposed.applications[1].name = "AHU Control".into();
        assert_eq!(
            validate_project_write(&current, &proposed, &app_write_precondition(), &registry),
            Ok(())
        );
    }

    #[test]
    fn project_write_rejects_stale_project_revision_without_overwriting() {
        let (registry, current) = revision_fixture();
        let mut proposed = current.clone();
        proposed.revision = 13;
        proposed.applications[1].revision = 8;
        let mut precondition = app_write_precondition();
        precondition.expected_project_revision = 11;
        assert_eq!(
            validate_project_write(&current, &proposed, &precondition, &registry),
            Err(ProjectModelError::StaleProjectRevision {
                expected: 11,
                actual: 12,
            })
        );
    }

    #[test]
    fn project_write_rejects_stale_application_revision() {
        let (registry, current) = revision_fixture();
        let mut proposed = current.clone();
        proposed.revision = 13;
        proposed.applications[1].revision = 8;
        let mut precondition = app_write_precondition();
        precondition.application.as_mut().unwrap().expected_revision = 6;
        assert_eq!(
            validate_project_write(&current, &proposed, &precondition, &registry),
            Err(ProjectModelError::StaleApplicationRevision {
                application_id: "controller-app".into(),
                expected: 6,
                actual: 7,
            })
        );
    }

    #[test]
    fn application_scoped_write_cannot_overwrite_another_application() {
        let (registry, current) = revision_fixture();
        let mut proposed = current.clone();
        proposed.revision = 13;
        proposed.applications[1].revision = 8;
        proposed.applications[0].name = "Overwritten SCADA".into();
        assert_eq!(
            validate_project_write(&current, &proposed, &app_write_precondition(), &registry),
            Err(ProjectModelError::ApplicationScopedWriteChangedOtherApplications)
        );
    }

    #[test]
    fn project_write_requires_exactly_next_revision() {
        let (registry, current) = revision_fixture();
        let mut proposed = current.clone();
        proposed.revision = 14;
        proposed.applications[1].revision = 8;
        assert_eq!(
            validate_project_write(&current, &proposed, &app_write_precondition(), &registry),
            Err(ProjectModelError::InvalidNextProjectRevision {
                expected: 13,
                actual: 14,
            })
        );
    }

    #[test]
    fn project_document_round_trip_is_versioned_and_validated() {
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
                graph: FbdGraph::default(),
                pages: vec![],
            }],
        };
        let encoded = encode_project_document(&project, &registry).unwrap();
        assert_eq!(
            decode_project_document(&encoded, &registry).unwrap(),
            project
        );
        assert!(String::from_utf8(encoded)
            .unwrap()
            .starts_with("{\"schema_version\":2,"));
    }

    #[test]
    fn project_document_rejects_unknown_fields_and_unsupported_versions() {
        let registry = standard_logic_block_registry().unwrap();
        let unknown = br#"{"schema_version":1,"project":{"id":"site-a","name":"Site A","revision":1,"applications":[]},"extra":true}"#;
        assert!(matches!(
            decode_project_document(unknown, &registry),
            Err(ProjectModelError::Serialization(_))
        ));
        let unsupported = br#"{"schema_version":3,"project":{"id":"site-a","name":"Site A","revision":1,"applications":[]}}"#;
        assert_eq!(
            decode_project_document(unsupported, &registry),
            Err(ProjectModelError::UnsupportedDocumentSchema(3))
        );
    }

    #[test]
    fn project_document_rejects_oversized_payload() {
        let registry = standard_logic_block_registry().unwrap();
        let oversized = vec![b' '; MAX_PROJECT_DOCUMENT_BYTES + 1];
        assert_eq!(
            decode_project_document(&oversized, &registry),
            Err(ProjectModelError::DocumentTooLarge)
        );
    }
}

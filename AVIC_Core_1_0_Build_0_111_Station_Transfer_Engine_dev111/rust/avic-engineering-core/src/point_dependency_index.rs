//! Reverse dependency index for canonical Station Points.
//!
//! The index is derived from persisted engineering documents. It is not a
//! second source of truth and never stores live values or quality. This first
//! slice indexes persisted FBD Point bindings and FBD-derived Point ownership;
//! Graphics, alarm, history and schedule consumers are added only when their
//! canonical persisted models exist.
use crate::point_binding_contract::point_value_type_to_port_type;
use crate::point_binding_store::{FbdPointBinding, StationBindingDocument};
use crate::project_model::SystemProject;
use crate::station_model::{PointOwner, StationDomainDocument};
use crate::{BlockTypeRegistry, InputCardinality, PortDirection};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PointDependencyConsumer {
    FbdInput {
        application_id: String,
        block_id: String,
        port_id: String,
    },
    FbdDerivedOutput {
        application_id: String,
        block_id: String,
        port_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PointDependency {
    pub point_id: String,
    pub consumer: PointDependencyConsumer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointDependencyIndexError {
    ProjectStationMismatch,
    ApplicationNotFound,
    StaleStationDocument,
    StationNotFound,
    DuplicatePointId(String),
    BindingDocumentMismatch,
    StaleBindingDocument,
    PointNotFound(String),
    DuplicateConsumer { block_id: String, port_id: String },
    RequiredInputUnconnected { block_id: String, port_id: String },
    InvalidReference(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationFbdCompileError {
    Dependency(PointDependencyIndexError),
    Compile(crate::CompileError),
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PointDependencyIndex {
    by_point: BTreeMap<String, Vec<PointDependency>>,
    by_fbd_block: BTreeMap<(String, String), Vec<PointDependency>>,
}

/// Compile one application only after validating its Station Point bindings
/// against the same Project + Station + Binding snapshot.
pub fn compile_station_application(
    project: &SystemProject,
    station_document: &StationDomainDocument,
    station_id: &str,
    binding_documents: &[StationBindingDocument],
    registry: &BlockTypeRegistry,
) -> Result<crate::FbdIr, StationFbdCompileError> {
    let index = PointDependencyIndex::build(
        project,
        station_document,
        station_id,
        binding_documents,
        registry,
    )
    .map_err(StationFbdCompileError::Dependency)?;
    index
        .validate_required_inputs(project, station_document, station_id, registry)
        .map_err(StationFbdCompileError::Dependency)?;
    let application = project
        .applications
        .iter()
        .find(|application| application.id == station_document.application_id)
        .ok_or(StationFbdCompileError::Dependency(
            PointDependencyIndexError::ApplicationNotFound,
        ))?;
    crate::compile_graph_with_external_inputs(
        registry,
        &application.graph,
        &index.external_input_ports(),
    )
    .map_err(StationFbdCompileError::Compile)
}

impl PointDependencyIndex {
    /// Build a deterministic reverse index from one consistent Project +
    /// Station snapshot and its already-loaded binding documents.
    pub fn build(
        project: &SystemProject,
        station_document: &StationDomainDocument,
        station_id: &str,
        binding_documents: &[StationBindingDocument],
        registry: &BlockTypeRegistry,
    ) -> Result<Self, PointDependencyIndexError> {
        if project.id != station_document.project_id {
            return Err(PointDependencyIndexError::ProjectStationMismatch);
        }
        let application = project
            .applications
            .iter()
            .find(|app| app.id == station_document.application_id)
            .ok_or(PointDependencyIndexError::ApplicationNotFound)?;
        if application.revision != station_document.application_revision {
            return Err(PointDependencyIndexError::StaleStationDocument);
        }
        let station = station_document
            .stations
            .iter()
            .find(|station| station.id == station_id)
            .ok_or(PointDependencyIndexError::StationNotFound)?;

        let mut index = Self::default();
        for point in &station.points {
            if index.by_point.contains_key(&point.id) {
                return Err(PointDependencyIndexError::DuplicatePointId(
                    point.id.clone(),
                ));
            }
            index.by_point.insert(point.id.clone(), Vec::new());
            if let PointOwner::FbdDerived {
                application_id,
                block_id,
                port_id,
            } = &point.owner
            {
                if application_id != &application.id
                    || point.id.trim().is_empty()
                    || block_id.trim().is_empty()
                    || port_id.trim().is_empty()
                {
                    return Err(PointDependencyIndexError::InvalidReference(
                        point.id.clone(),
                    ));
                }
                let block = application
                    .graph
                    .blocks
                    .iter()
                    .find(|block| block.id == *block_id)
                    .ok_or_else(|| PointDependencyIndexError::InvalidReference(block_id.clone()))?;
                let descriptor = registry
                    .get(&block.type_id, block.type_version)
                    .ok_or_else(|| PointDependencyIndexError::InvalidReference(block_id.clone()))?;
                let port = descriptor
                    .ports
                    .iter()
                    .find(|port| port.id == *port_id)
                    .ok_or_else(|| PointDependencyIndexError::InvalidReference(port_id.clone()))?;
                let point_type = point_value_type_to_port_type(&point.value_type)
                    .map_err(|_| PointDependencyIndexError::InvalidReference(point.id.clone()))?;
                if port.direction != PortDirection::Output || port.value_type != point_type {
                    return Err(PointDependencyIndexError::InvalidReference(
                        point.id.clone(),
                    ));
                }
                let dependency = PointDependency {
                    point_id: point.id.clone(),
                    consumer: PointDependencyConsumer::FbdDerivedOutput {
                        application_id: application_id.clone(),
                        block_id: block_id.clone(),
                        port_id: port_id.clone(),
                    },
                };
                index.add(dependency);
            }
        }

        // A required input is occupied by exactly one source: either an
        // internal FBD wire or an external Station Point binding.
        let mut occupied_inputs: std::collections::BTreeSet<(String, String)> = application
            .graph
            .connections
            .iter()
            .map(|connection| {
                (
                    connection.target_block_id.clone(),
                    connection.target_port_id.clone(),
                )
            })
            .collect();
        let mut seen_consumers = std::collections::BTreeSet::new();
        for document in binding_documents {
            if document.project_id != project.id
                || document.application_id != application.id
                || document.station_id != station_id
            {
                return Err(PointDependencyIndexError::BindingDocumentMismatch);
            }
            if document.project_revision != project.revision
                || document.application_revision != application.revision
                || document.station_document_revision != station_document.revision
                || document.station_revision != station.revision
            {
                return Err(PointDependencyIndexError::StaleBindingDocument);
            }
            for binding in &document.bindings {
                if !seen_consumers.insert((binding.block_id.as_str(), binding.port_id.as_str())) {
                    return Err(PointDependencyIndexError::DuplicateConsumer {
                        block_id: binding.block_id.clone(),
                        port_id: binding.port_id.clone(),
                    });
                }
                let block = application
                    .graph
                    .blocks
                    .iter()
                    .find(|block| block.id == binding.block_id)
                    .ok_or_else(|| {
                        PointDependencyIndexError::InvalidReference(binding.block_id.clone())
                    })?;
                let descriptor = registry
                    .get(&block.type_id, block.type_version)
                    .ok_or_else(|| {
                        PointDependencyIndexError::InvalidReference(binding.block_id.clone())
                    })?;
                let port = descriptor
                    .ports
                    .iter()
                    .find(|port| port.id == binding.port_id)
                    .ok_or_else(|| {
                        PointDependencyIndexError::InvalidReference(binding.port_id.clone())
                    })?;
                if port.direction != PortDirection::Input {
                    return Err(PointDependencyIndexError::InvalidReference(
                        binding.port_id.clone(),
                    ));
                }
                let input_key = (binding.block_id.clone(), binding.port_id.clone());
                if !occupied_inputs.insert(input_key) {
                    return Err(PointDependencyIndexError::DuplicateConsumer {
                        block_id: binding.block_id.clone(),
                        port_id: binding.port_id.clone(),
                    });
                }
                let point = station
                    .points
                    .iter()
                    .find(|point| point.id == binding.point_id)
                    .ok_or_else(|| {
                        PointDependencyIndexError::PointNotFound(binding.point_id.clone())
                    })?;
                if point.revision != binding.point_revision
                    || point_value_type_to_port_type(&point.value_type)
                        .map_or(true, |point_type| point_type != port.value_type)
                {
                    return Err(PointDependencyIndexError::InvalidReference(
                        binding.point_id.clone(),
                    ));
                }
                let dependency = PointDependency {
                    point_id: binding.point_id.clone(),
                    consumer: PointDependencyConsumer::FbdInput {
                        application_id: application.id.clone(),
                        block_id: binding.block_id.clone(),
                        port_id: binding.port_id.clone(),
                    },
                };
                index.add(dependency);
            }
        }
        for dependencies in index.by_point.values_mut() {
            dependencies.sort();
            dependencies.dedup();
        }
        for dependencies in index.by_fbd_block.values_mut() {
            dependencies.sort();
            dependencies.dedup();
        }
        Ok(index)
    }

    fn add(&mut self, dependency: PointDependency) {
        let block_key = match &dependency.consumer {
            PointDependencyConsumer::FbdInput {
                application_id,
                block_id,
                ..
            }
            | PointDependencyConsumer::FbdDerivedOutput {
                application_id,
                block_id,
                ..
            } => Some((application_id.clone(), block_id.clone())),
        };
        self.by_point
            .entry(dependency.point_id.clone())
            .or_default()
            .push(dependency.clone());
        if let Some(key) = block_key {
            self.by_fbd_block.entry(key).or_default().push(dependency);
        }
    }

    /// Check execution completeness without preventing incomplete engineering
    /// drafts from being persisted in the Transactional Store.
    pub fn validate_required_inputs(
        &self,
        project: &SystemProject,
        station_document: &StationDomainDocument,
        station_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<(), PointDependencyIndexError> {
        if project.id != station_document.project_id {
            return Err(PointDependencyIndexError::ProjectStationMismatch);
        }
        let application = project
            .applications
            .iter()
            .find(|application| application.id == station_document.application_id)
            .ok_or(PointDependencyIndexError::ApplicationNotFound)?;
        if application.revision != station_document.application_revision {
            return Err(PointDependencyIndexError::StaleStationDocument);
        }
        if !station_document
            .stations
            .iter()
            .any(|station| station.id == station_id)
        {
            return Err(PointDependencyIndexError::StationNotFound);
        }

        let mut occupied_inputs: BTreeSet<(String, String)> = application
            .graph
            .connections
            .iter()
            .map(|connection| {
                (
                    connection.target_block_id.clone(),
                    connection.target_port_id.clone(),
                )
            })
            .collect();
        occupied_inputs.extend(self.external_input_ports());
        for block in &application.graph.blocks {
            let descriptor = registry
                .get(&block.type_id, block.type_version)
                .ok_or_else(|| PointDependencyIndexError::InvalidReference(block.id.clone()))?;
            for port in &descriptor.ports {
                if port.direction == PortDirection::Input
                    && port.cardinality == Some(InputCardinality::RequiredSingle)
                    && !occupied_inputs.contains(&(block.id.clone(), port.id.clone()))
                {
                    return Err(PointDependencyIndexError::RequiredInputUnconnected {
                        block_id: block.id.clone(),
                        port_id: port.id.clone(),
                    });
                }
            }
        }
        Ok(())
    }

    /// Return the exact external FBD input ports backed by Station Points.
    /// The index is scoped to one application/station snapshot.
    pub fn external_input_ports(&self) -> BTreeSet<(String, String)> {
        self.by_fbd_block
            .values()
            .flatten()
            .filter_map(|dependency| match &dependency.consumer {
                PointDependencyConsumer::FbdInput {
                    block_id, port_id, ..
                } => Some((block_id.clone(), port_id.clone())),
                PointDependencyConsumer::FbdDerivedOutput { .. } => None,
            })
            .collect()
    }

    pub fn dependencies_for_point(&self, point_id: &str) -> &[PointDependency] {
        self.by_point
            .get(point_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn dependencies_for_fbd_block(
        &self,
        application_id: &str,
        block_id: &str,
    ) -> &[PointDependency] {
        self.by_fbd_block
            .get(&(application_id.to_owned(), block_id.to_owned()))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn ensure_point_has_no_consumers(
        &self,
        point_id: &str,
    ) -> Result<(), Vec<PointDependency>> {
        let dependencies = self.dependencies_for_point(point_id);
        if dependencies.is_empty() {
            Ok(())
        } else {
            Err(dependencies.to_vec())
        }
    }

    pub fn ensure_fbd_block_has_no_point_dependencies(
        &self,
        application_id: &str,
        block_id: &str,
    ) -> Result<(), Vec<PointDependency>> {
        let dependencies = self.dependencies_for_fbd_block(application_id, block_id);
        if dependencies.is_empty() {
            Ok(())
        } else {
            Err(dependencies.to_vec())
        }
    }

    /// Convenience helper for tests and consumers that need to inspect a
    /// persisted binding without changing the canonical binding document.
    pub fn contains_binding(&self, binding: &FbdPointBinding) -> bool {
        self.dependencies_for_point(&binding.point_id)
            .iter()
            .any(|dependency| {
                matches!(&dependency.consumer,
                PointDependencyConsumer::FbdInput { block_id, port_id, .. }
                if block_id == &binding.block_id && port_id == &binding.port_id)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point_binding_store::FbdPointBinding;
    use crate::project_model::{Application, ApplicationKind, ExecutionTarget};
    use crate::station_model::{
        Point, PointAccess, PointDirection, PointOwner, PointValueType, QualitySemantics,
        ScalarType as StationScalar, Station, StationDomainDocument, UnitDimension,
        STATION_MODEL_SCHEMA_VERSION,
    };
    use crate::{
        standard_logic_block_registry, BlockTypeDescriptor, FbdGraph, GraphBlock, InputCardinality,
        PortDescriptor, PortDirection, PortType, ScalarType, Unit,
    };

    fn fixture() -> (SystemProject, StationDomainDocument, BlockTypeRegistry) {
        let mut registry = standard_logic_block_registry().unwrap();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.point_sink".into(),
                version: 1,
                stateful: false,
                ports: vec![
                    PortDescriptor {
                        id: "IN".into(),
                        direction: PortDirection::Input,
                        value_type: PortType {
                            scalar: ScalarType::F64,
                            unit: Unit::Celsius,
                        },
                        cardinality: Some(InputCardinality::RequiredSingle),
                    },
                    PortDescriptor {
                        id: "OUT".into(),
                        direction: PortDirection::Output,
                        value_type: PortType {
                            scalar: ScalarType::F64,
                            unit: Unit::Celsius,
                        },
                        cardinality: None,
                    },
                ],
            })
            .unwrap();

        let project = SystemProject {
            id: "p".into(),
            name: "Project".into(),
            revision: 1,
            applications: vec![Application {
                id: "a".into(),
                name: "App".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::ScadaHost {
                    host_id: "host".into(),
                },
                revision: 1,
                graph: FbdGraph {
                    blocks: vec![GraphBlock {
                        id: "sink".into(),
                        type_id: "avic.test.point_sink".into(),
                        type_version: 1,
                    }],
                    connections: vec![],
                },
                pages: vec![],
            }],
        };
        let point = Point {
            id: "space.temp".into(),
            name: "Space Temperature".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: StationScalar::F64,
                dimension: UnitDimension::Temperature,
                unit_code: "degC".into(),
            },
            direction: PointDirection::Input,
            access: PointAccess::ReadOnly,
            owner: PointOwner::Virtual,
            quality_semantics: QualitySemantics::NotProvidedBySource,
            bacnet_proxy: None,
        };
        let derived = Point {
            id: "calc.temp".into(),
            name: "Calculated Temperature".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: StationScalar::F64,
                dimension: UnitDimension::Temperature,
                unit_code: "degC".into(),
            },
            direction: PointDirection::Output,
            access: PointAccess::ReadOnly,
            owner: PointOwner::FbdDerived {
                application_id: "a".into(),
                block_id: "sink".into(),
                port_id: "OUT".into(),
            },
            quality_semantics: QualitySemantics::NotProvidedBySource,
            bacnet_proxy: None,
        };
        let station = StationDomainDocument {
            schema_version: STATION_MODEL_SCHEMA_VERSION,
            project_id: "p".into(),
            application_id: "a".into(),
            application_revision: 1,
            revision: 1,
            driver_catalog: vec![],
            stations: vec![Station {
                id: "s".into(),
                name: "Station".into(),
                revision: 1,
                networks: vec![],
                points: vec![point, derived],
                interlocks: vec![],
                bacnet_schedules: vec![],
                bacnet_calendars: vec![],
                bacnet_notification_classes: vec![],
                bacnet_event_enrollments: vec![],
                bacnet_trend_logs: vec![],
            }],
            discovery_inbox: vec![],
        };
        (project, station, registry)
    }

    fn bindings() -> StationBindingDocument {
        StationBindingDocument {
            schema_version: 1,
            project_id: "p".into(),
            application_id: "a".into(),
            station_id: "s".into(),
            revision: 1,
            project_revision: 1,
            application_revision: 1,
            station_document_revision: 1,
            station_revision: 1,
            bindings: vec![FbdPointBinding {
                binding_id: "b1".into(),
                point_id: "space.temp".into(),
                point_revision: 1,
                block_id: "sink".into(),
                port_id: "IN".into(),
            }],
        }
    }

    #[test]
    fn rejects_required_inputs_without_internal_wire_or_station_binding() {
        let (project, station, registry) = fixture();
        let index = PointDependencyIndex::build(&project, &station, "s", &[], &registry)
            .expect("draft snapshots may persist before required inputs are bound");
        assert_eq!(
            index.validate_required_inputs(&project, &station, "s", &registry),
            Err(PointDependencyIndexError::RequiredInputUnconnected {
                block_id: "sink".into(),
                port_id: "IN".into(),
            })
        );
    }

    #[test]
    fn station_compile_accepts_complete_external_point_bindings() {
        let (project, station, registry) = fixture();
        let ir = compile_station_application(&project, &station, "s", &[bindings()], &registry)
            .expect("the Station Point binding completes the required FBD input");
        assert_eq!(ir.blocks.len(), 1);
    }

    #[test]
    fn indexes_fbd_consumers_and_derived_point_owners() {
        let (project, station, registry) = fixture();
        let index =
            PointDependencyIndex::build(&project, &station, "s", &[bindings()], &registry).unwrap();
        assert_eq!(index.dependencies_for_point("space.temp").len(), 1);
        assert_eq!(index.dependencies_for_point("calc.temp").len(), 1);
        assert_eq!(index.dependencies_for_fbd_block("a", "sink").len(), 2);
    }

    #[test]
    fn point_delete_is_blocked_while_fbd_input_binding_exists() {
        let (project, station, registry) = fixture();
        let index =
            PointDependencyIndex::build(&project, &station, "s", &[bindings()], &registry).unwrap();
        let dependencies = index
            .ensure_point_has_no_consumers("space.temp")
            .unwrap_err();
        assert!(matches!(
            &dependencies[0].consumer,
            PointDependencyConsumer::FbdInput { .. }
        ));
    }

    #[test]
    fn fbd_block_delete_is_blocked_while_point_references_its_output() {
        let (project, station, registry) = fixture();
        let index = PointDependencyIndex::build(&project, &station, "s", &[], &registry).unwrap();
        let dependencies = index
            .ensure_fbd_block_has_no_point_dependencies("a", "sink")
            .unwrap_err();
        assert!(matches!(
            &dependencies[0].consumer,
            PointDependencyConsumer::FbdDerivedOutput { .. }
        ));
    }

    #[test]
    fn stale_binding_snapshot_fails_closed() {
        let (project, station, registry) = fixture();
        let mut document = bindings();
        document.station_document_revision = 0;
        assert!(matches!(
            PointDependencyIndex::build(&project, &station, "s", &[document], &registry),
            Err(PointDependencyIndexError::StaleBindingDocument)
        ));
    }
    #[test]
    fn rejects_binding_to_missing_or_non_input_port() {
        let (project, station, registry) = fixture();
        let mut document = bindings();
        document.bindings[0].port_id = "MISSING".into();
        assert!(matches!(
            PointDependencyIndex::build(&project, &station, "s", &[document], &registry),
            Err(PointDependencyIndexError::InvalidReference(_))
        ));
    }

    #[test]
    fn rejects_stale_point_revision_in_binding_snapshot() {
        let (project, station, registry) = fixture();
        let mut document = bindings();
        document.bindings[0].point_revision = 0;
        assert!(matches!(
            PointDependencyIndex::build(&project, &station, "s", &[document], &registry),
            Err(PointDependencyIndexError::InvalidReference(_))
        ));
    }
}

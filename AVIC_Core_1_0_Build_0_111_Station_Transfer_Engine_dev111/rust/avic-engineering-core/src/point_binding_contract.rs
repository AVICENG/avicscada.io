//! Canonical Point binding contract shared by FBD and Graphics consumers.
//!
//! This module validates references; it does not persist bindings, mutate a
//! Project, execute commands, or render graphics. A later Engineering API
//! command must perform authorization and atomic revision-checked persistence.

use crate::{
    project_model::{Application, SystemProject},
    station_model::{
        Point, PointAccess, PointDirection, PointOwner, PointValueType,
        ScalarType as StationScalar, StationDomainDocument, UnitDimension,
    },
    BlockTypeRegistry, PortDirection, PortType, ScalarType as FbdScalar, Unit,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointBindingPrecondition {
    pub project_revision: u64,
    pub application_revision: u64,
    pub station_document_revision: u64,
    pub station_revision: u64,
    pub point_revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphicBindingRole {
    Display,
    Animation,
    CommandTarget,
}

/// A consumer reference is contextual. The source remains the Station's one
/// canonical Point; FBD ports and Graphics elements never own Point copies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PointBindingConsumer {
    FbdInput {
        application_id: String,
        block_id: String,
        port_id: String,
    },
    GraphicElement {
        application_id: String,
        page_id: String,
        element_id: String,
        role: GraphicBindingRole,
        /// Obtained from the validated Graphics widget/port descriptor,
        /// never inferred from a label or browser-provided display value.
        expected_type: PortType,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointBindingRequest {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub point_id: String,
    pub precondition: PointBindingPrecondition,
    pub consumer: PointBindingConsumer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointBindingContractError {
    InvalidIdentity,
    ProjectRevisionConflict { expected: u64, actual: u64 },
    ApplicationRevisionConflict { expected: u64, actual: u64 },
    StationRevisionConflict { expected: u64, actual: u64 },
    PointRevisionConflict { expected: u64, actual: u64 },
    ProjectApplicationMismatch,
    ApplicationNotFound,
    StationDocumentMismatch,
    StationNotFound,
    PointNotFound,
    PointIsWriteOnly,
    PointIsNotCommandable,
    UnsupportedPointScalar,
    UnsupportedPointUnit(String),
    PointDimensionMismatch,
    PointTypeMismatch,
    FbdBlockNotFound,
    FbdPortNotFound,
    FbdPortIsNotInput,
    FbdDerivedOwnerMismatch,
    FbdDerivedPortIsNotOutput,
    FbdDerivedPointDirectionMismatch,
    FbdOutputCannotFeedSameApplicationInput,
    FbdOutputCannotBeCommandTarget,
    InvalidGraphicIdentity,
}

/// Validate one proposed link against a consistent, already-loaded canonical
/// Project + Station snapshot. The caller remains responsible for loading both
/// from a consistent store snapshot, enforcing RBAC, and committing any write
/// with the same revisions in an atomic compare-and-swap transaction.
pub fn validate_point_binding(
    project: &SystemProject,
    station_document: &StationDomainDocument,
    registry: &BlockTypeRegistry,
    request: &PointBindingRequest,
) -> Result<(), PointBindingContractError> {
    if request.project_id.trim().is_empty()
        || request.application_id.trim().is_empty()
        || request.station_id.trim().is_empty()
        || request.point_id.trim().is_empty()
    {
        return Err(PointBindingContractError::InvalidIdentity);
    }
    if project.id != request.project_id || station_document.project_id != request.project_id {
        return Err(PointBindingContractError::ProjectApplicationMismatch);
    }
    if project.revision != request.precondition.project_revision {
        return Err(PointBindingContractError::ProjectRevisionConflict {
            expected: request.precondition.project_revision,
            actual: project.revision,
        });
    }
    let application = project
        .applications
        .iter()
        .find(|application| application.id == request.application_id)
        .ok_or(PointBindingContractError::ApplicationNotFound)?;
    if application.revision != request.precondition.application_revision {
        return Err(PointBindingContractError::ApplicationRevisionConflict {
            expected: request.precondition.application_revision,
            actual: application.revision,
        });
    }
    if station_document.application_id != request.application_id
        || station_document.application_revision != application.revision
    {
        return Err(PointBindingContractError::StationDocumentMismatch);
    }
    if station_document.revision != request.precondition.station_document_revision {
        return Err(PointBindingContractError::StationRevisionConflict {
            expected: request.precondition.station_document_revision,
            actual: station_document.revision,
        });
    }
    let station = station_document
        .stations
        .iter()
        .find(|station| station.id == request.station_id)
        .ok_or(PointBindingContractError::StationNotFound)?;
    if station.revision != request.precondition.station_revision {
        return Err(PointBindingContractError::StationRevisionConflict {
            expected: request.precondition.station_revision,
            actual: station.revision,
        });
    }
    let point = station
        .points
        .iter()
        .find(|point| point.id == request.point_id)
        .ok_or(PointBindingContractError::PointNotFound)?;
    if point.revision != request.precondition.point_revision {
        return Err(PointBindingContractError::PointRevisionConflict {
            expected: request.precondition.point_revision,
            actual: point.revision,
        });
    }

    let point_type = point_value_type_to_port_type(&point.value_type)?;
    validate_fbd_derived_owner(point, application, registry, &point_type)?;
    let is_fbd_derived = matches!(&point.owner, PointOwner::FbdDerived { .. });

    match &request.consumer {
        PointBindingConsumer::FbdInput {
            application_id,
            block_id,
            port_id,
        } => {
            if application_id != &application.id
                || block_id.trim().is_empty()
                || port_id.trim().is_empty()
            {
                return Err(PointBindingContractError::InvalidIdentity);
            }
            if point.access == PointAccess::WriteOnly {
                return Err(PointBindingContractError::PointIsWriteOnly);
            }
            if is_fbd_derived {
                // Intra-application FBD flow must be an explicit GraphConnection,
                // never a hidden Point-reference edge that bypasses cycle analysis.
                return Err(PointBindingContractError::FbdOutputCannotFeedSameApplicationInput);
            }
            let block = application
                .graph
                .blocks
                .iter()
                .find(|block| block.id == *block_id)
                .ok_or(PointBindingContractError::FbdBlockNotFound)?;
            let descriptor = registry
                .get(&block.type_id, block.type_version)
                .ok_or(PointBindingContractError::FbdPortNotFound)?;
            let port = descriptor
                .ports
                .iter()
                .find(|port| port.id == *port_id)
                .ok_or(PointBindingContractError::FbdPortNotFound)?;
            if port.direction != PortDirection::Input {
                return Err(PointBindingContractError::FbdPortIsNotInput);
            }
            if port.value_type != point_type {
                return Err(PointBindingContractError::PointTypeMismatch);
            }
        }
        PointBindingConsumer::GraphicElement {
            application_id,
            page_id,
            element_id,
            role,
            expected_type,
        } => {
            if application_id != &application.id
                || page_id.trim().is_empty()
                || element_id.trim().is_empty()
            {
                return Err(PointBindingContractError::InvalidGraphicIdentity);
            }
            if expected_type != &point_type {
                return Err(PointBindingContractError::PointTypeMismatch);
            }
            match role {
                GraphicBindingRole::Display | GraphicBindingRole::Animation => {
                    if point.access == PointAccess::WriteOnly {
                        return Err(PointBindingContractError::PointIsWriteOnly);
                    }
                }
                GraphicBindingRole::CommandTarget => {
                    if is_fbd_derived {
                        return Err(PointBindingContractError::FbdOutputCannotBeCommandTarget);
                    }
                    if point.access == PointAccess::ReadOnly
                        || point.direction == PointDirection::Input
                    {
                        return Err(PointBindingContractError::PointIsNotCommandable);
                    }
                    // A Graphic command widget is only a command request surface.
                    // It never writes the Point or Worker directly; execution must
                    // go through the Rust Command Engine and its interlocks.
                }
            }
        }
    }
    Ok(())
}

/// Convert the Station's stable scalar/unit identity to the exact FBD type.
/// Unsupported units fail closed; display strings are never used as type data.
pub fn point_value_type_to_port_type(
    value_type: &PointValueType,
) -> Result<PortType, PointBindingContractError> {
    let scalar = match value_type.scalar {
        StationScalar::Bool => FbdScalar::Bool,
        StationScalar::I32 => FbdScalar::I32,
        StationScalar::I64 => FbdScalar::I64,
        StationScalar::U32 => FbdScalar::U32,
        StationScalar::U64 => FbdScalar::U64,
        StationScalar::F32 => FbdScalar::F32,
        StationScalar::F64 => FbdScalar::F64,
        StationScalar::String => FbdScalar::String,
    };
    let unit = match value_type.unit_code.as_str() {
        "1" => Unit::None,
        "%" => Unit::Percent,
        "degC" => Unit::Celsius,
        "K" => Unit::Kelvin,
        "degF" => Unit::Fahrenheit,
        "Pa" => Unit::Pascal,
        "kPa" => Unit::Kilopascal,
        "bar" => Unit::Bar,
        "m3/h" => Unit::CubicMetersPerHour,
        "m" => Unit::Meters,
        "s" => Unit::Seconds,
        "min" => Unit::Minutes,
        "A" => Unit::Amperes,
        "V" => Unit::Volts,
        "W" => Unit::Watts,
        "kW" => Unit::Kilowatts,
        "Wh" => Unit::WattHours,
        "kWh" => Unit::KilowattHours,
        other => {
            return Err(PointBindingContractError::UnsupportedPointUnit(
                other.to_owned(),
            ))
        }
    };
    let dimension_matches = matches!(
        (value_type.dimension, unit.dimension()),
        (
            UnitDimension::Dimensionless,
            crate::Dimension::Dimensionless
        ) | (UnitDimension::Temperature, crate::Dimension::Temperature)
            | (UnitDimension::Pressure, crate::Dimension::Pressure)
            | (UnitDimension::Flow, crate::Dimension::Flow)
            | (UnitDimension::Length, crate::Dimension::Length)
            | (UnitDimension::Time, crate::Dimension::Time)
            | (
                UnitDimension::Electrical,
                crate::Dimension::ElectricalCurrent
            )
            | (UnitDimension::Electrical, crate::Dimension::Voltage)
            | (UnitDimension::Electrical, crate::Dimension::Power)
            | (UnitDimension::Energy, crate::Dimension::Energy)
    );
    if !dimension_matches {
        return Err(PointBindingContractError::PointDimensionMismatch);
    }
    Ok(PortType { scalar, unit })
}

fn validate_fbd_derived_owner(
    point: &Point,
    application: &Application,
    registry: &BlockTypeRegistry,
    point_type: &PortType,
) -> Result<(), PointBindingContractError> {
    let PointOwner::FbdDerived {
        application_id,
        block_id,
        port_id,
    } = &point.owner
    else {
        return Ok(());
    };
    if application_id != &application.id {
        return Err(PointBindingContractError::FbdDerivedOwnerMismatch);
    }
    if point.direction != PointDirection::Output {
        return Err(PointBindingContractError::FbdDerivedPointDirectionMismatch);
    }
    let block = application
        .graph
        .blocks
        .iter()
        .find(|block| block.id == *block_id)
        .ok_or(PointBindingContractError::FbdBlockNotFound)?;
    let descriptor = registry
        .get(&block.type_id, block.type_version)
        .ok_or(PointBindingContractError::FbdPortNotFound)?;
    let port = descriptor
        .ports
        .iter()
        .find(|port| port.id == *port_id)
        .ok_or(PointBindingContractError::FbdPortNotFound)?;
    if port.direction != PortDirection::Output {
        return Err(PointBindingContractError::FbdDerivedPortIsNotOutput);
    }
    if &port.value_type != point_type {
        return Err(PointBindingContractError::PointTypeMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        project_model::{ApplicationKind, ExecutionTarget},
        standard_logic_block_registry,
        station_model::{
            Point, PointDirection, PointOwner, PointValueType, QualitySemantics, ScalarType,
            Station, STATION_MODEL_SCHEMA_VERSION,
        },
        BlockTypeDescriptor, FbdGraph, GraphBlock, PortDescriptor, PortType as FbdPortType,
        ScalarType as FbdScalarType, Unit,
    };

    fn fixtures() -> (SystemProject, StationDomainDocument, BlockTypeRegistry) {
        let mut registry = standard_logic_block_registry().unwrap();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.temperature_sink".into(),
                version: 1,
                stateful: false,
                ports: vec![PortDescriptor {
                    id: "IN".into(),
                    direction: PortDirection::Input,
                    value_type: FbdPortType {
                        scalar: FbdScalarType::F64,
                        unit: Unit::Celsius,
                    },
                    cardinality: Some(crate::InputCardinality::RequiredSingle),
                }],
            })
            .unwrap();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.temperature_source".into(),
                version: 1,
                stateful: true,
                ports: vec![PortDescriptor {
                    id: "OUT".into(),
                    direction: PortDirection::Output,
                    value_type: FbdPortType {
                        scalar: FbdScalarType::F64,
                        unit: Unit::Celsius,
                    },
                    cardinality: None,
                }],
            })
            .unwrap();
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 7,
            applications: vec![Application {
                id: "scada-app".into(),
                name: "SCADA".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::ScadaHost {
                    host_id: "host-a".into(),
                },
                revision: 3,
                graph: FbdGraph {
                    blocks: vec![
                        GraphBlock {
                            id: "sink".into(),
                            type_id: "avic.test.temperature_sink".into(),
                            type_version: 1,
                        },
                        GraphBlock {
                            id: "source".into(),
                            type_id: "avic.test.temperature_source".into(),
                            type_version: 1,
                        },
                    ],
                    connections: vec![],
                },
                pages: vec![],
            }],
        };
        let station_document = StationDomainDocument {
            schema_version: STATION_MODEL_SCHEMA_VERSION,
            project_id: "site-a".into(),
            application_id: "scada-app".into(),
            application_revision: 3,
            revision: 11,
            driver_catalog: vec![],
            stations: vec![Station {
                id: "station-a".into(),
                name: "Main Station".into(),
                revision: 5,
                networks: vec![],
                points: vec![
                    Point {
                        id: "space.temp".into(),
                        name: "Space Temperature".into(),
                        revision: 2,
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
                        id: "supply.temp".into(),
                        name: "Supply Temperature".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::F64,
                            dimension: UnitDimension::Temperature,
                            unit_code: "degC".into(),
                        },
                        direction: PointDirection::Output,
                        access: PointAccess::ReadWrite,
                        owner: PointOwner::FbdDerived {
                            application_id: "scada-app".into(),
                            block_id: "source".into(),
                            port_id: "OUT".into(),
                        },
                        quality_semantics: QualitySemantics::DerivedFromInputs,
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
        };
        (project, station_document, registry)
    }

    fn request(consumer: PointBindingConsumer, point_id: &str) -> PointBindingRequest {
        PointBindingRequest {
            project_id: "site-a".into(),
            application_id: "scada-app".into(),
            station_id: "station-a".into(),
            point_id: point_id.into(),
            precondition: PointBindingPrecondition {
                project_revision: 7,
                application_revision: 3,
                station_document_revision: 11,
                station_revision: 5,
                point_revision: if point_id == "space.temp" { 2 } else { 1 },
            },
            consumer,
        }
    }

    #[test]
    fn physical_or_virtual_point_can_bind_to_a_type_exact_fbd_input() {
        let (project, station, registry) = fixtures();
        let binding = request(
            PointBindingConsumer::FbdInput {
                application_id: "scada-app".into(),
                block_id: "sink".into(),
                port_id: "IN".into(),
            },
            "space.temp",
        );
        assert_eq!(
            validate_point_binding(&project, &station, &registry, &binding),
            Ok(())
        );
    }

    #[test]
    fn fbd_derived_point_is_resolved_as_the_exact_graph_output() {
        let (project, station, registry) = fixtures();
        let binding = request(
            PointBindingConsumer::GraphicElement {
                application_id: "scada-app".into(),
                page_id: "ahu-page".into(),
                element_id: "supply-label".into(),
                role: GraphicBindingRole::Display,
                expected_type: FbdPortType {
                    scalar: FbdScalarType::F64,
                    unit: Unit::Celsius,
                },
            },
            "supply.temp",
        );
        assert_eq!(
            validate_point_binding(&project, &station, &registry, &binding),
            Ok(())
        );
    }

    #[test]
    fn graphics_command_target_requires_writable_output_point() {
        let (project, station, registry) = fixtures();
        let read_only = request(
            PointBindingConsumer::GraphicElement {
                application_id: "scada-app".into(),
                page_id: "ahu-page".into(),
                element_id: "setpoint".into(),
                role: GraphicBindingRole::CommandTarget,
                expected_type: FbdPortType {
                    scalar: FbdScalarType::F64,
                    unit: Unit::Celsius,
                },
            },
            "space.temp",
        );
        assert_eq!(
            validate_point_binding(&project, &station, &registry, &read_only),
            Err(PointBindingContractError::PointIsNotCommandable)
        );
    }

    #[test]
    fn fbd_derived_output_cannot_be_rebound_as_same_application_input() {
        let (project, station, registry) = fixtures();
        let binding = request(
            PointBindingConsumer::FbdInput {
                application_id: "scada-app".into(),
                block_id: "sink".into(),
                port_id: "IN".into(),
            },
            "supply.temp",
        );
        assert_eq!(
            validate_point_binding(&project, &station, &registry, &binding),
            Err(PointBindingContractError::FbdOutputCannotFeedSameApplicationInput)
        );
    }

    #[test]
    fn fbd_derived_output_cannot_be_a_graphics_command_target() {
        let (project, station, registry) = fixtures();
        let binding = request(
            PointBindingConsumer::GraphicElement {
                application_id: "scada-app".into(),
                page_id: "ahu-page".into(),
                element_id: "command".into(),
                role: GraphicBindingRole::CommandTarget,
                expected_type: FbdPortType {
                    scalar: FbdScalarType::F64,
                    unit: Unit::Celsius,
                },
            },
            "supply.temp",
        );
        assert_eq!(
            validate_point_binding(&project, &station, &registry, &binding),
            Err(PointBindingContractError::FbdOutputCannotBeCommandTarget)
        );
    }

    #[test]
    fn stale_point_revision_is_rejected() {
        let (project, station, registry) = fixtures();
        let mut binding = request(
            PointBindingConsumer::FbdInput {
                application_id: "scada-app".into(),
                block_id: "sink".into(),
                port_id: "IN".into(),
            },
            "space.temp",
        );
        binding.precondition.point_revision = 1;
        assert_eq!(
            validate_point_binding(&project, &station, &registry, &binding),
            Err(PointBindingContractError::PointRevisionConflict {
                expected: 1,
                actual: 2
            })
        );
    }

    #[test]
    fn fbd_input_rejects_unit_mismatch() {
        let (project, mut station, registry) = fixtures();
        station.stations[0].points[0].value_type.unit_code = "K".into();
        let binding = request(
            PointBindingConsumer::FbdInput {
                application_id: "scada-app".into(),
                block_id: "sink".into(),
                port_id: "IN".into(),
            },
            "space.temp",
        );
        assert_eq!(
            validate_point_binding(&project, &station, &registry, &binding),
            Err(PointBindingContractError::PointTypeMismatch)
        );
    }
}

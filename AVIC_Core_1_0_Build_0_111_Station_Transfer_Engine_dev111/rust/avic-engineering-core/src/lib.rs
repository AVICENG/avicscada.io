//! AVIC canonical FBD type-system foundation.
//!
//! This crate is part of the Engineering Core, not the Station Runtime or
//! Supervisor. It validates immutable block/port contracts; it does not
//! execute graphs, schedule control tasks, or issue physical commands.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Niagara BBMD Broadcast Distribution Table and Foreign Device Table lifecycle.
pub mod bacnet_bbmd;
pub mod bacnet_object_type_catalog;
pub mod bacnet_point_discovery;
pub mod bacnet_point_manager;
pub mod bacnet_property_metadata_catalog;

pub mod ai_assistant;
pub mod bacnet_application_value;
/// Niagara BACnet File Export Manager row projection over trusted Station file metadata.
pub mod bacnet_atomic_file;
/// Separate Niagara BACnet AWS device commands, backup and restore contracts.
pub mod bacnet_aws;
/// Niagara BACnet AWS Device Manager job execution and response settlement.
pub mod bacnet_aws_device_jobs;
/// Niagara BACnet AWS Backup/Restore servlet routes and secure Station transfer boundary.
pub mod bacnet_aws_transfer_http;
pub mod bacnet_config_discovery;
/// Shared nested-tag decoder and property-envelope validator for all BACnet Creators.
pub mod bacnet_creator_decode;
/// Niagara typed CreateObject initial-value decoders for Station managers.
pub mod bacnet_creator_initial_values;
/// Niagara BACnet Device Manager I-Am discovery and explicit Learn acceptance.
pub mod bacnet_device_discovery;
/// Niagara Device Manager Change Device ID preflight/ACK/readback job state machine.
pub mod bacnet_device_id_job;
/// Niagara BACnet Device Manager editable configuration and operational columns.
pub mod bacnet_device_manager;
/// Niagara BACnet Device Override capability negotiation and safe service mask.
pub mod bacnet_device_overrides;
/// Niagara BACnet transport counters, latency recorder and bounded wiretap.
pub mod bacnet_diagnostics;
/// Niagara AWS Event Log Import ReadRange cursor and durable archive batches.
pub mod bacnet_event_log_import;
/// Niagara BACnet EventProcessor alarm correlation and AcknowledgeAlarm workflow.
pub mod bacnet_event_processor;
pub mod bacnet_file_manager;
/// Niagara BACnet TrendLog/TrendLogMultiple ReadRange history import workflow.
pub mod bacnet_history_import;
pub mod bacnet_management_jobs;
pub mod bacnet_manager_contract;
pub mod bacnet_niagara_property_catalog;
/// Niagara BACnet Calendar/Schedule/TrendLog creator and deletor property tables.
pub mod bacnet_object_creator_contract;
/// Separate Niagara BACnet OWS device manager and event-query job contracts.
pub mod bacnet_ows;
/// Niagara OWS GetEventInformation and GetAlarmSummary Station query lifecycle.
pub mod bacnet_ows_event_queries;
/// BACnet/IP and MS/TP link ports under one shared BACnet network.
pub mod bacnet_port_contract;
/// Niagara BBacnetTrendLogRemoteExt lifecycle, COV renewal and polling fallback.
pub mod bacnet_remote_trend_log;
pub mod bacnet_schedule_discovery;
pub mod bacnet_schedule_import;
/// Niagara BACnet Schedule Import/Export extensions and device-manager jobs.
pub mod bacnet_schedule_manager;
/// Niagara Schedule type-change job and per-property write outcomes.
pub mod bacnet_schedule_type_change;
/// Rust-owned BACnet Schedule/Calendar property wire encoder.
pub mod bacnet_schedule_wire_encode;
/// Niagara-derived BACnet Calendar descriptors and CalendarEntry semantics.
pub mod bacnet_server_calendar;
/// Niagara-derived BACnet Server object export and writable-slot arbitration.
pub mod bacnet_server_contract;
/// Rust-owned BACnet COV subscription lifecycle and generation fencing.
pub mod bacnet_server_cov;
/// Rust-owned BACnet COV change evaluation and delivery acknowledgement.
pub mod bacnet_server_cov_publish;
/// Niagara-derived BACnet DeviceHandler DCC and ReinitializeDevice state machine.
pub mod bacnet_server_device;
/// Niagara-derived BACnet Notification Class and Event Enrollment resources.
pub mod bacnet_server_events;
/// Rust-owned BACnet ReadFile/WriteFile transfer validation and commit plans.
pub mod bacnet_server_file;
/// Niagara-derived Atomic File SimpleError/Reject mapping.
pub mod bacnet_server_file_error;
/// Rust-owned BACnet TrendLog/TrendLogMultiple bounded log buffers.
pub mod bacnet_server_history;
/// Shared Niagara CreateObject/DeleteObject point lifecycle for BACnet server and engineering managers.
pub mod bacnet_server_object_lifecycle;
/// Typed Niagara-aligned BACnet Schedule and History export descriptors.
pub mod bacnet_server_read;
pub mod bacnet_server_resources;
/// Typed BACnet Schedule weekly/exception programs and target bindings.
pub mod bacnet_server_schedule;
/// Rust-owned BACnet confirmed-service dispatcher for RP/RPM/WP/WPM.
pub mod bacnet_server_service;
/// Rust-owned BACnet WriteProperty and WritePropertyMultiple authorization gate.
pub mod bacnet_server_write;
/// Niagara BACnet TrendLog typed records, discovery and local rolling buffer.
pub mod bacnet_trend_log_records;
/// Niagara BBacnetVirtualGateway/Object/Property Station-owned contracts.
pub mod bacnet_virtual_gateway;
pub mod driver_protocol_config;
pub mod durable_project_store;
pub mod engineering_tree_service;
pub mod interface_contracts;
pub mod modbus_mapping_contract;
pub mod niagara_agent_registry;
pub mod point_binding_contract;
pub mod point_binding_store;
pub mod point_dependency_index;
pub mod project_model;
pub mod project_store;
pub mod station_artifact_draft;
/// Canonical Station-owned file resources projected by protocol File Managers.
pub mod station_file_resource;
/// Generation-scoped authoritative Station History identity catalog for TrendLog bindings.
pub mod station_history_manager;
pub mod station_model;
mod station_tree_api;
pub mod transaction_manifest;
pub mod transactional_engineering_store;
pub mod tree_api;

pub const FBD_TYPE_SCHEMA_VERSION: u16 = 1;
pub const MAX_TYPE_ID_BYTES: usize = 128;
pub const MAX_PORT_ID_BYTES: usize = 128;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub enum ScalarType {
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dimension {
    Dimensionless,
    Temperature,
    Pressure,
    Flow,
    Length,
    Time,
    ElectricalCurrent,
    Voltage,
    Power,
    Energy,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub enum Unit {
    None,
    Celsius,
    Kelvin,
    Fahrenheit,
    Pascal,
    Kilopascal,
    Bar,
    Percent,
    CubicMetersPerHour,
    Meters,
    Seconds,
    Minutes,
    Amperes,
    Volts,
    Watts,
    Kilowatts,
    WattHours,
    KilowattHours,
}

impl Unit {
    pub const fn dimension(self) -> Dimension {
        match self {
            Self::None | Self::Percent => Dimension::Dimensionless,
            Self::Celsius | Self::Kelvin | Self::Fahrenheit => Dimension::Temperature,
            Self::Pascal | Self::Kilopascal | Self::Bar => Dimension::Pressure,
            Self::CubicMetersPerHour => Dimension::Flow,
            Self::Meters => Dimension::Length,
            Self::Seconds | Self::Minutes => Dimension::Time,
            Self::Amperes => Dimension::ElectricalCurrent,
            Self::Volts => Dimension::Voltage,
            Self::Watts | Self::Kilowatts => Dimension::Power,
            Self::WattHours | Self::KilowattHours => Dimension::Energy,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub enum PortDirection {
    Input,
    Output,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub enum InputCardinality {
    RequiredSingle,
    OptionalSingle,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PortType {
    pub scalar: ScalarType,
    pub unit: Unit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortDescriptor {
    pub id: String,
    pub direction: PortDirection,
    pub value_type: PortType,
    pub cardinality: Option<InputCardinality>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockTypeDescriptor {
    pub type_id: String,
    pub version: u32,
    /// Stateful blocks form explicit scan boundaries for feedback graphs.
    pub stateful: bool,
    pub ports: Vec<PortDescriptor>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeSystemError {
    InvalidTypeId,
    InvalidVersion,
    InvalidPortId,
    DuplicatePortId(String),
    OutputHasInputCardinality(String),
    InputMissingCardinality(String),
    UnitDimensionMismatch {
        source: Unit,
        target: Unit,
    },
    UnitMismatch {
        source: Unit,
        target: Unit,
    },
    DuplicateBlockType {
        type_id: String,
        version: u32,
    },
    ScalarTypeMismatch {
        source: ScalarType,
        target: ScalarType,
    },
    WrongPortDirection,
}

fn valid_id(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b))
}

impl BlockTypeDescriptor {
    /// Validate a versioned immutable block interface before it enters the registry.
    pub fn validate(&self) -> Result<(), TypeSystemError> {
        if !valid_id(&self.type_id, MAX_TYPE_ID_BYTES) {
            return Err(TypeSystemError::InvalidTypeId);
        }
        if self.version == 0 {
            return Err(TypeSystemError::InvalidVersion);
        }

        let mut ids = BTreeSet::new();
        for port in &self.ports {
            if !valid_id(&port.id, MAX_PORT_ID_BYTES) {
                return Err(TypeSystemError::InvalidPortId);
            }
            if !ids.insert(port.id.as_str()) {
                return Err(TypeSystemError::DuplicatePortId(port.id.clone()));
            }
            match (port.direction, port.cardinality) {
                (PortDirection::Input, None) => {
                    return Err(TypeSystemError::InputMissingCardinality(port.id.clone()))
                }
                (PortDirection::Output, Some(_)) => {
                    return Err(TypeSystemError::OutputHasInputCardinality(port.id.clone()))
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Compatibility is deliberately exact for scalar type and dimensional for units.
/// Conversion between units must be represented by an explicit conversion block.
pub fn validate_connection(
    source: &PortDescriptor,
    target: &PortDescriptor,
) -> Result<(), TypeSystemError> {
    if source.direction != PortDirection::Output || target.direction != PortDirection::Input {
        return Err(TypeSystemError::WrongPortDirection);
    }
    if source.value_type.scalar != target.value_type.scalar {
        return Err(TypeSystemError::ScalarTypeMismatch {
            source: source.value_type.scalar,
            target: target.value_type.scalar,
        });
    }
    if source.value_type.unit.dimension() != target.value_type.unit.dimension() {
        return Err(TypeSystemError::UnitDimensionMismatch {
            source: source.value_type.unit,
            target: target.value_type.unit,
        });
    }
    if source.value_type.unit != target.value_type.unit {
        return Err(TypeSystemError::UnitMismatch {
            source: source.value_type.unit,
            target: target.value_type.unit,
        });
    }
    Ok(())
}

pub const MAX_GRAPH_BLOCKS: usize = 100_000;
pub const MAX_GRAPH_CONNECTIONS: usize = 500_000;
pub const MAX_GRAPH_ID_BYTES: usize = 128;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GraphBlock {
    pub id: String,
    pub type_id: String,
    pub type_version: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GraphConnection {
    pub id: String,
    pub source_block_id: String,
    pub source_port_id: String,
    pub target_block_id: String,
    pub target_port_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct FbdGraph {
    pub blocks: Vec<GraphBlock>,
    pub connections: Vec<GraphConnection>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphValidationError {
    TooManyBlocks,
    TooManyConnections,
    InvalidBlockId(String),
    DuplicateBlockId(String),
    UnknownBlockType {
        block_id: String,
        type_id: String,
        version: u32,
    },
    InvalidBlockType {
        block_id: String,
        reason: TypeSystemError,
    },
    InvalidConnectionId(String),
    DuplicateConnectionId(String),
    UnknownSourceBlock(String),
    UnknownTargetBlock(String),
    UnknownSourcePort {
        block_id: String,
        port_id: String,
    },
    UnknownTargetPort {
        block_id: String,
        port_id: String,
    },
    IncompatibleConnection {
        connection_id: String,
        reason: TypeSystemError,
    },
    InputAlreadyConnected {
        block_id: String,
        port_id: String,
    },
    ExternalInputNotInput {
        block_id: String,
        port_id: String,
    },
    RequiredInputUnconnected {
        block_id: String,
        port_id: String,
    },
    CombinationalCycle,
}

/// Immutable registry used by graph validation and later by the compiler.
/// The registry key includes the explicit block type version.
#[derive(Clone, Debug, Default)]
pub struct BlockTypeRegistry {
    descriptors: BTreeMap<(String, u32), BlockTypeDescriptor>,
}

impl BlockTypeRegistry {
    pub fn register(&mut self, descriptor: BlockTypeDescriptor) -> Result<(), TypeSystemError> {
        descriptor.validate()?;
        let key = (descriptor.type_id.clone(), descriptor.version);
        if self.descriptors.contains_key(&key) {
            return Err(TypeSystemError::DuplicateBlockType {
                type_id: descriptor.type_id,
                version: descriptor.version,
            });
        }
        self.descriptors.insert(key, descriptor);
        Ok(())
    }

    pub fn get(&self, type_id: &str, version: u32) -> Option<&BlockTypeDescriptor> {
        self.descriptors.get(&(type_id.to_owned(), version))
    }

    /// Validate an executable FBD graph, including required input completeness.
    pub fn validate_graph(&self, graph: &FbdGraph) -> Result<(), GraphValidationError> {
        self.validate_graph_with_input_completeness(graph, true)
    }

    /// Validate a graph while it is being engineered. Required inputs may be
    /// supplied later by Station Point bindings; compiler/activation validation
    /// must still call validate_graph or the aggregate binding-aware validator.
    pub fn validate_graph_structure(&self, graph: &FbdGraph) -> Result<(), GraphValidationError> {
        self.validate_graph_with_input_completeness(graph, false)
    }

    /// Validate a graph whose external input ports have been resolved to
    /// Station Point bindings in the same immutable engineering snapshot.
    pub fn validate_graph_with_external_inputs(
        &self,
        graph: &FbdGraph,
        external_inputs: &BTreeSet<(String, String)>,
    ) -> Result<(), GraphValidationError> {
        self.validate_graph_structure(graph)?;
        let blocks: BTreeMap<&str, &GraphBlock> = graph
            .blocks
            .iter()
            .map(|block| (block.id.as_str(), block))
            .collect();
        let mut occupied: BTreeSet<(String, String)> = graph
            .connections
            .iter()
            .map(|connection| {
                (
                    connection.target_block_id.clone(),
                    connection.target_port_id.clone(),
                )
            })
            .collect();
        for (block_id, port_id) in external_inputs {
            let block = blocks
                .get(block_id.as_str())
                .ok_or_else(|| GraphValidationError::UnknownTargetBlock(block_id.clone()))?;
            let descriptor = self
                .get(&block.type_id, block.type_version)
                .ok_or_else(|| GraphValidationError::UnknownBlockType {
                    block_id: block.id.clone(),
                    type_id: block.type_id.clone(),
                    version: block.type_version,
                })?;
            let port = descriptor
                .ports
                .iter()
                .find(|port| port.id == *port_id)
                .ok_or_else(|| GraphValidationError::UnknownTargetPort {
                    block_id: block_id.clone(),
                    port_id: port_id.clone(),
                })?;
            if port.direction != PortDirection::Input {
                return Err(GraphValidationError::ExternalInputNotInput {
                    block_id: block_id.clone(),
                    port_id: port_id.clone(),
                });
            }
            if !occupied.insert((block_id.clone(), port_id.clone())) {
                return Err(GraphValidationError::InputAlreadyConnected {
                    block_id: block_id.clone(),
                    port_id: port_id.clone(),
                });
            }
        }
        for block in &graph.blocks {
            let descriptor = self
                .get(&block.type_id, block.type_version)
                .expect("structure validation checked block descriptors");
            for port in &descriptor.ports {
                if port.direction == PortDirection::Input
                    && port.cardinality == Some(InputCardinality::RequiredSingle)
                    && !occupied.contains(&(block.id.clone(), port.id.clone()))
                {
                    return Err(GraphValidationError::RequiredInputUnconnected {
                        block_id: block.id.clone(),
                        port_id: port.id.clone(),
                    });
                }
            }
        }
        Ok(())
    }

    fn validate_graph_with_input_completeness(
        &self,
        graph: &FbdGraph,
        require_required_inputs: bool,
    ) -> Result<(), GraphValidationError> {
        if graph.blocks.len() > MAX_GRAPH_BLOCKS {
            return Err(GraphValidationError::TooManyBlocks);
        }
        if graph.connections.len() > MAX_GRAPH_CONNECTIONS {
            return Err(GraphValidationError::TooManyConnections);
        }

        let mut blocks = BTreeMap::new();
        let mut descriptors = BTreeMap::new();
        for block in &graph.blocks {
            if !valid_id(&block.id, MAX_GRAPH_ID_BYTES) {
                return Err(GraphValidationError::InvalidBlockId(block.id.clone()));
            }
            if blocks.insert(block.id.as_str(), block).is_some() {
                return Err(GraphValidationError::DuplicateBlockId(block.id.clone()));
            }
            let descriptor = self
                .get(&block.type_id, block.type_version)
                .ok_or_else(|| GraphValidationError::UnknownBlockType {
                    block_id: block.id.clone(),
                    type_id: block.type_id.clone(),
                    version: block.type_version,
                })?;
            descriptor
                .validate()
                .map_err(|reason| GraphValidationError::InvalidBlockType {
                    block_id: block.id.clone(),
                    reason,
                })?;
            descriptors.insert(block.id.as_str(), descriptor);
        }

        let mut connection_ids = BTreeSet::new();
        let mut occupied_inputs = BTreeSet::new();
        // Remove stateful vertices from the combinational dependency graph.
        // Any cycle remaining after their removal is an implicit combinational loop.
        let mut adjacency: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut indegree: BTreeMap<&str, usize> = BTreeMap::new();
        for block in &graph.blocks {
            indegree.insert(block.id.as_str(), 0);
        }

        for connection in &graph.connections {
            if !valid_id(&connection.id, MAX_GRAPH_ID_BYTES) {
                return Err(GraphValidationError::InvalidConnectionId(
                    connection.id.clone(),
                ));
            }
            if !connection_ids.insert(connection.id.as_str()) {
                return Err(GraphValidationError::DuplicateConnectionId(
                    connection.id.clone(),
                ));
            }
            let source_block =
                blocks
                    .get(connection.source_block_id.as_str())
                    .ok_or_else(|| {
                        GraphValidationError::UnknownSourceBlock(connection.source_block_id.clone())
                    })?;
            let target_block =
                blocks
                    .get(connection.target_block_id.as_str())
                    .ok_or_else(|| {
                        GraphValidationError::UnknownTargetBlock(connection.target_block_id.clone())
                    })?;
            let source_descriptor = descriptors[connection.source_block_id.as_str()];
            let target_descriptor = descriptors[connection.target_block_id.as_str()];
            let source_port = source_descriptor
                .ports
                .iter()
                .find(|port| port.id == connection.source_port_id)
                .ok_or_else(|| GraphValidationError::UnknownSourcePort {
                    block_id: source_block.id.clone(),
                    port_id: connection.source_port_id.clone(),
                })?;
            let target_port = target_descriptor
                .ports
                .iter()
                .find(|port| port.id == connection.target_port_id)
                .ok_or_else(|| GraphValidationError::UnknownTargetPort {
                    block_id: target_block.id.clone(),
                    port_id: connection.target_port_id.clone(),
                })?;

            validate_connection(source_port, target_port).map_err(|reason| {
                GraphValidationError::IncompatibleConnection {
                    connection_id: connection.id.clone(),
                    reason,
                }
            })?;
            if !occupied_inputs.insert((target_block.id.as_str(), target_port.id.as_str())) {
                return Err(GraphValidationError::InputAlreadyConnected {
                    block_id: target_block.id.clone(),
                    port_id: target_port.id.clone(),
                });
            }

            let source_is_stateful = source_descriptor.stateful;
            let target_is_stateful = target_descriptor.stateful;
            if !source_is_stateful && !target_is_stateful {
                let targets = adjacency.entry(source_block.id.as_str()).or_default();
                if targets.insert(target_block.id.as_str()) {
                    *indegree
                        .get_mut(target_block.id.as_str())
                        .expect("validated target block") += 1;
                }
            }
        }

        for block in &graph.blocks {
            let descriptor = descriptors[block.id.as_str()];
            for port in &descriptor.ports {
                if require_required_inputs
                    && port.direction == PortDirection::Input
                    && port.cardinality == Some(InputCardinality::RequiredSingle)
                    && !occupied_inputs.contains(&(block.id.as_str(), port.id.as_str()))
                {
                    return Err(GraphValidationError::RequiredInputUnconnected {
                        block_id: block.id.clone(),
                        port_id: port.id.clone(),
                    });
                }
            }
        }

        // Kahn topological pass over the combinational subgraph.
        let mut ready: BTreeSet<&str> = indegree
            .iter()
            .filter_map(|(id, degree)| (*degree == 0).then_some(*id))
            .collect();
        let mut visited = 0usize;
        while let Some(node) = ready.pop_first() {
            visited += 1;
            if let Some(targets) = adjacency.get(node) {
                for target in targets {
                    let degree = indegree.get_mut(target).expect("validated target block");
                    *degree -= 1;
                    if *degree == 0 {
                        ready.insert(target);
                    }
                }
            }
        }
        if visited != graph.blocks.len() {
            return Err(GraphValidationError::CombinationalCycle);
        }
        Ok(())
    }
}

/// Construct the initial versioned standard Boolean block interfaces.
/// This registers contracts only; execution semantics belong to Station Runtime.
pub fn standard_logic_block_registry() -> Result<BlockTypeRegistry, TypeSystemError> {
    let mut registry = BlockTypeRegistry::default();
    let bool_input = |id: &str| PortDescriptor {
        id: id.into(),
        direction: PortDirection::Input,
        value_type: PortType {
            scalar: ScalarType::Bool,
            unit: Unit::None,
        },
        cardinality: Some(InputCardinality::RequiredSingle),
    };
    let bool_output = |id: &str| PortDescriptor {
        id: id.into(),
        direction: PortDirection::Output,
        value_type: PortType {
            scalar: ScalarType::Bool,
            unit: Unit::None,
        },
        cardinality: None,
    };

    for (type_id, ports) in [
        (
            "avic.logic.and",
            vec![bool_input("A"), bool_input("B"), bool_output("OUT")],
        ),
        (
            "avic.logic.or",
            vec![bool_input("A"), bool_input("B"), bool_output("OUT")],
        ),
        (
            "avic.logic.xor",
            vec![bool_input("A"), bool_input("B"), bool_output("OUT")],
        ),
        ("avic.logic.not", vec![bool_input("IN"), bool_output("OUT")]),
    ] {
        registry.register(BlockTypeDescriptor {
            type_id: type_id.into(),
            version: 1,
            stateful: false,
            ports,
        })?;
    }

    // Explicit external Boolean input. Runtime values are admitted through
    // Generation/Artifact-fenced Station Runtime ingress, never graph literals.
    registry.register(BlockTypeDescriptor {
        type_id: "avic.io.bool_input".into(),
        version: 1,
        stateful: false,
        ports: vec![bool_output("OUT")],
    })?;
    // External output blocks are sinks. Station Runtime surfaces their values
    // as intents; physical writes remain exclusively under Command Engine.
    registry.register(BlockTypeDescriptor {
        type_id: "avic.io.bool_output".into(),
        version: 1,
        stateful: false,
        ports: vec![bool_input("IN")],
    })?;

    // Initial F64 numeric FBD contracts are deliberately dimensionless. The
    // Rust Station Runtime executes this arithmetic/comparison subset with
    // finite-value checks; other scalar types and unit-aware conversion remain
    // unavailable until explicit conversion and dimension rules are defined.
    let float64_input = |id: &str| PortDescriptor {
        id: id.into(),
        direction: PortDirection::Input,
        value_type: PortType {
            scalar: ScalarType::F64,
            unit: Unit::None,
        },
        cardinality: Some(InputCardinality::RequiredSingle),
    };
    let float64_output = |id: &str| PortDescriptor {
        id: id.into(),
        direction: PortDirection::Output,
        value_type: PortType {
            scalar: ScalarType::F64,
            unit: Unit::None,
        },
        cardinality: None,
    };
    let bool_output = |id: &str| PortDescriptor {
        id: id.into(),
        direction: PortDirection::Output,
        value_type: PortType {
            scalar: ScalarType::Bool,
            unit: Unit::None,
        },
        cardinality: None,
    };
    registry.register(BlockTypeDescriptor {
        type_id: "avic.io.float64_input".into(),
        version: 1,
        stateful: false,
        ports: vec![float64_output("OUT")],
    })?;
    registry.register(BlockTypeDescriptor {
        type_id: "avic.io.float64_output".into(),
        version: 1,
        stateful: false,
        ports: vec![float64_input("IN")],
    })?;
    for type_id in [
        "avic.math.add",
        "avic.math.subtract",
        "avic.math.multiply",
        "avic.math.divide",
        "avic.math.minimum",
        "avic.math.maximum",
        "avic.math.average",
    ] {
        registry.register(BlockTypeDescriptor {
            type_id: type_id.into(),
            version: 1,
            stateful: false,
            ports: vec![
                float64_input("A"),
                float64_input("B"),
                float64_output("OUT"),
            ],
        })?;
    }
    for type_id in [
        "avic.compare.equal",
        "avic.compare.not_equal",
        "avic.compare.greater_than",
        "avic.compare.greater_than_equal",
        "avic.compare.less_than",
        "avic.compare.less_than_equal",
    ] {
        registry.register(BlockTypeDescriptor {
            type_id: type_id.into(),
            version: 1,
            stateful: false,
            ports: vec![float64_input("A"), float64_input("B"), bool_output("OUT")],
        })?;
    }

    registry.register(BlockTypeDescriptor {
        type_id: "avic.math.absolute".into(),
        version: 1,
        stateful: false,
        ports: vec![float64_input("IN"), float64_output("OUT")],
    })?;

    // DELAY is explicitly stateful: it is the only initial feedback boundary.
    registry.register(BlockTypeDescriptor {
        type_id: "avic.logic.delay".into(),
        version: 1,
        stateful: true,
        ports: vec![bool_input("IN"), bool_output("OUT")],
    })?;
    Ok(registry)
}

pub const FBD_IR_SCHEMA_VERSION: u16 = 1;
pub const FBD_COMPILER_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CompiledBlock {
    pub id: String,
    pub type_id: String,
    pub type_version: u32,
    pub stateful: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CompiledConnection {
    pub id: String,
    pub source_block_id: String,
    pub source_port_id: String,
    pub target_block_id: String,
    pub target_port_id: String,
}

/// Deterministic, validated FBD intermediate representation.
/// This is an engineering artifact description, not executable bytecode.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct FbdIr {
    pub schema_version: u16,
    pub compiler_version: u32,
    /// Sorted by stable block ID, independent of editor insertion order.
    pub blocks: Vec<CompiledBlock>,
    /// Sorted by stable connection ID.
    pub connections: Vec<CompiledConnection>,
    /// Topological order for combinational blocks only.
    pub combinational_order: Vec<String>,
    /// Stateful nodes are explicit scan boundaries, not in combinational_order.
    pub stateful_blocks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompileError {
    Graph(GraphValidationError),
    InternalInvariant(String),
}

/// Compile a graph into stable IR. Validation is always repeated at the
/// compiler boundary; callers cannot bypass graph/type/feedback checks.
pub fn compile_graph(
    registry: &BlockTypeRegistry,
    graph: &FbdGraph,
) -> Result<FbdIr, CompileError> {
    compile_graph_with_external_inputs(registry, graph, &BTreeSet::new())
}

/// Compile after Station Point bindings have been validated against the same
/// Project + Station snapshot. The external port set must come from that snapshot.
pub fn compile_graph_with_external_inputs(
    registry: &BlockTypeRegistry,
    graph: &FbdGraph,
    external_inputs: &BTreeSet<(String, String)>,
) -> Result<FbdIr, CompileError> {
    registry
        .validate_graph_with_external_inputs(graph, external_inputs)
        .map_err(CompileError::Graph)?;

    let mut blocks = Vec::with_capacity(graph.blocks.len());
    let mut stateful_blocks = Vec::new();
    let mut stateful_by_id: BTreeMap<&str, bool> = BTreeMap::new();
    let mut indegree: BTreeMap<&str, usize> = BTreeMap::new();
    let mut adjacency: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();

    for block in &graph.blocks {
        let descriptor = registry
            .get(&block.type_id, block.type_version)
            .ok_or_else(|| {
                CompileError::InternalInvariant(format!(
                    "validated block type disappeared: {}@{}",
                    block.type_id, block.type_version
                ))
            })?;
        blocks.push(CompiledBlock {
            id: block.id.clone(),
            type_id: block.type_id.clone(),
            type_version: block.type_version,
            stateful: descriptor.stateful,
        });
        stateful_by_id.insert(block.id.as_str(), descriptor.stateful);
        if descriptor.stateful {
            stateful_blocks.push(block.id.clone());
        } else {
            indegree.insert(block.id.as_str(), 0);
        }
    }

    for connection in &graph.connections {
        let source_is_stateful = stateful_by_id
            .get(connection.source_block_id.as_str())
            .copied()
            .ok_or_else(|| {
                CompileError::InternalInvariant(format!(
                    "validated source block disappeared: {}",
                    connection.source_block_id
                ))
            })?;
        let target_is_stateful = stateful_by_id
            .get(connection.target_block_id.as_str())
            .copied()
            .ok_or_else(|| {
                CompileError::InternalInvariant(format!(
                    "validated target block disappeared: {}",
                    connection.target_block_id
                ))
            })?;
        if !source_is_stateful && !target_is_stateful {
            let targets = adjacency
                .entry(connection.source_block_id.as_str())
                .or_default();
            if targets.insert(connection.target_block_id.as_str()) {
                let degree = indegree
                    .get_mut(connection.target_block_id.as_str())
                    .ok_or_else(|| {
                        CompileError::InternalInvariant(format!(
                            "combinational target has no indegree: {}",
                            connection.target_block_id
                        ))
                    })?;
                *degree += 1;
            }
        }
    }

    let mut ready: BTreeSet<&str> = indegree
        .iter()
        .filter_map(|(id, degree)| (*degree == 0).then_some(*id))
        .collect();
    let mut combinational_order = Vec::with_capacity(indegree.len());
    while let Some(node) = ready.pop_first() {
        combinational_order.push(node.to_owned());
        if let Some(targets) = adjacency.get(node) {
            for target in targets {
                let degree = indegree.get_mut(target).ok_or_else(|| {
                    CompileError::InternalInvariant(format!(
                        "topological target has no indegree: {target}"
                    ))
                })?;
                *degree = degree.checked_sub(1).ok_or_else(|| {
                    CompileError::InternalInvariant(format!(
                        "topological indegree underflow: {target}"
                    ))
                })?;
                if *degree == 0 {
                    ready.insert(target);
                }
            }
        }
    }

    blocks.sort_by(|left, right| left.id.cmp(&right.id));
    stateful_blocks.sort();
    let mut connections: Vec<CompiledConnection> = graph
        .connections
        .iter()
        .map(|connection| CompiledConnection {
            id: connection.id.clone(),
            source_block_id: connection.source_block_id.clone(),
            source_port_id: connection.source_port_id.clone(),
            target_block_id: connection.target_block_id.clone(),
            target_port_id: connection.target_port_id.clone(),
        })
        .collect();
    connections.sort_by(|left, right| left.id.cmp(&right.id));

    Ok(FbdIr {
        schema_version: FBD_IR_SCHEMA_VERSION,
        compiler_version: FBD_COMPILER_VERSION,
        blocks,
        connections,
        combinational_order,
        stateful_blocks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(
        id: &str,
        direction: PortDirection,
        scalar: ScalarType,
        unit: Unit,
        cardinality: Option<InputCardinality>,
    ) -> PortDescriptor {
        PortDescriptor {
            id: id.into(),
            direction,
            value_type: PortType { scalar, unit },
            cardinality,
        }
    }

    #[test]
    fn block_descriptor_requires_unique_ids_and_valid_direction_metadata() {
        let valid = BlockTypeDescriptor {
            type_id: "avic.logic.and".into(),
            version: 1,
            stateful: false,
            ports: vec![
                port(
                    "a",
                    PortDirection::Input,
                    ScalarType::Bool,
                    Unit::None,
                    Some(InputCardinality::RequiredSingle),
                ),
                port(
                    "out",
                    PortDirection::Output,
                    ScalarType::Bool,
                    Unit::None,
                    None,
                ),
            ],
        };
        assert_eq!(valid.validate(), Ok(()));

        let mut duplicate = valid.clone();
        duplicate.ports.push(duplicate.ports[0].clone());
        assert_eq!(
            duplicate.validate(),
            Err(TypeSystemError::DuplicatePortId("a".into()))
        );

        let mut malformed = valid;
        malformed.ports[1].cardinality = Some(InputCardinality::OptionalSingle);
        assert_eq!(
            malformed.validate(),
            Err(TypeSystemError::OutputHasInputCardinality("out".into()))
        );
    }

    #[test]
    fn standard_registry_exposes_versioned_dimensionless_numeric_contracts() {
        let registry = standard_logic_block_registry().unwrap();
        let add = registry.get("avic.math.add", 1).unwrap();
        assert_eq!(add.ports.len(), 3);
        assert_eq!(add.ports[0].value_type.scalar, ScalarType::F64);
        assert_eq!(add.ports[1].value_type.scalar, ScalarType::F64);
        assert_eq!(add.ports[2].value_type.scalar, ScalarType::F64);
        assert_eq!(add.ports[0].value_type.unit, Unit::None);
        assert!(registry.get("avic.math.divide", 1).is_some());
        assert!(registry.get("avic.compare.greater_than", 1).is_some());
        assert!(registry.get("avic.io.float64_input", 1).is_some());
    }

    #[test]
    fn numeric_graph_contracts_compile_and_reject_wrong_scalar_types() {
        let registry = standard_logic_block_registry().unwrap();
        let graph = FbdGraph {
            blocks: vec![
                GraphBlock {
                    id: "left".into(),
                    type_id: "avic.io.float64_input".into(),
                    type_version: 1,
                },
                GraphBlock {
                    id: "right".into(),
                    type_id: "avic.io.float64_input".into(),
                    type_version: 1,
                },
                GraphBlock {
                    id: "sum".into(),
                    type_id: "avic.math.add".into(),
                    type_version: 1,
                },
            ],
            connections: vec![
                GraphConnection {
                    id: "left-to-a".into(),
                    source_block_id: "left".into(),
                    source_port_id: "OUT".into(),
                    target_block_id: "sum".into(),
                    target_port_id: "A".into(),
                },
                GraphConnection {
                    id: "right-to-b".into(),
                    source_block_id: "right".into(),
                    source_port_id: "OUT".into(),
                    target_block_id: "sum".into(),
                    target_port_id: "B".into(),
                },
            ],
        };
        assert!(compile_graph(&registry, &graph).is_ok());

        let mut wrong_scalar = registry.clone();
        wrong_scalar
            .register(BlockTypeDescriptor {
                type_id: "avic.io.int32_input".into(),
                version: 1,
                stateful: false,
                ports: vec![PortDescriptor {
                    id: "OUT".into(),
                    direction: PortDirection::Output,
                    value_type: PortType {
                        scalar: ScalarType::I32,
                        unit: Unit::None,
                    },
                    cardinality: None,
                }],
            })
            .unwrap();
        let invalid_graph = FbdGraph {
            blocks: vec![
                GraphBlock {
                    id: "integer".into(),
                    type_id: "avic.io.int32_input".into(),
                    type_version: 1,
                },
                GraphBlock {
                    id: "sum".into(),
                    type_id: "avic.math.add".into(),
                    type_version: 1,
                },
            ],
            connections: vec![GraphConnection {
                id: "integer-to-a".into(),
                source_block_id: "integer".into(),
                source_port_id: "OUT".into(),
                target_block_id: "sum".into(),
                target_port_id: "A".into(),
            }],
        };
        assert!(compile_graph(&wrong_scalar, &invalid_graph).is_err());
    }

    #[test]
    fn different_units_require_an_explicit_conversion_block() {
        let source = port(
            "out",
            PortDirection::Output,
            ScalarType::F64,
            Unit::Celsius,
            None,
        );
        let target = port(
            "in",
            PortDirection::Input,
            ScalarType::F64,
            Unit::Kelvin,
            Some(InputCardinality::RequiredSingle),
        );
        assert_eq!(
            validate_connection(&source, &target),
            Err(TypeSystemError::UnitMismatch {
                source: Unit::Celsius,
                target: Unit::Kelvin
            })
        );

        let wrong_dimension = port(
            "in",
            PortDirection::Input,
            ScalarType::F64,
            Unit::Pascal,
            Some(InputCardinality::RequiredSingle),
        );
        assert_eq!(
            validate_connection(&source, &wrong_dimension),
            Err(TypeSystemError::UnitDimensionMismatch {
                source: Unit::Celsius,
                target: Unit::Pascal
            })
        );
    }

    #[test]
    fn connection_rejects_scalar_mismatch_and_reversed_direction() {
        let output = port(
            "out",
            PortDirection::Output,
            ScalarType::F32,
            Unit::None,
            None,
        );
        let input = port(
            "in",
            PortDirection::Input,
            ScalarType::F64,
            Unit::None,
            Some(InputCardinality::RequiredSingle),
        );
        assert!(matches!(
            validate_connection(&output, &input),
            Err(TypeSystemError::ScalarTypeMismatch { .. })
        ));
        assert_eq!(
            validate_connection(&input, &output),
            Err(TypeSystemError::WrongPortDirection)
        );
    }

    #[test]
    fn unknown_or_unbounded_identifiers_are_rejected() {
        let mut descriptor = BlockTypeDescriptor {
            type_id: "bad type".into(),
            version: 1,
            stateful: false,
            ports: Vec::new(),
        };
        assert_eq!(descriptor.validate(), Err(TypeSystemError::InvalidTypeId));
        descriptor.type_id = "avic.logic.not".into();
        descriptor.version = 0;
        assert_eq!(descriptor.validate(), Err(TypeSystemError::InvalidVersion));
    }

    fn graph_registry() -> BlockTypeRegistry {
        let mut registry = BlockTypeRegistry::default();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.source".into(),
                version: 1,
                stateful: false,
                ports: vec![port(
                    "out",
                    PortDirection::Output,
                    ScalarType::Bool,
                    Unit::None,
                    None,
                )],
            })
            .unwrap();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.logic".into(),
                version: 1,
                stateful: false,
                ports: vec![
                    port(
                        "in",
                        PortDirection::Input,
                        ScalarType::Bool,
                        Unit::None,
                        Some(InputCardinality::RequiredSingle),
                    ),
                    port(
                        "out",
                        PortDirection::Output,
                        ScalarType::Bool,
                        Unit::None,
                        None,
                    ),
                ],
            })
            .unwrap();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.delay".into(),
                version: 1,
                stateful: true,
                ports: vec![
                    port(
                        "in",
                        PortDirection::Input,
                        ScalarType::Bool,
                        Unit::None,
                        Some(InputCardinality::RequiredSingle),
                    ),
                    port(
                        "out",
                        PortDirection::Output,
                        ScalarType::Bool,
                        Unit::None,
                        None,
                    ),
                ],
            })
            .unwrap();
        registry
    }

    fn block(id: &str, type_id: &str) -> GraphBlock {
        GraphBlock {
            id: id.into(),
            type_id: type_id.into(),
            type_version: 1,
        }
    }

    fn wire(id: &str, from: &str, to: &str) -> GraphConnection {
        GraphConnection {
            id: id.into(),
            source_block_id: from.into(),
            source_port_id: "out".into(),
            target_block_id: to.into(),
            target_port_id: "in".into(),
        }
    }

    #[test]
    fn graph_validator_accepts_complete_acyclic_graph() {
        let registry = graph_registry();
        let graph = FbdGraph {
            blocks: vec![
                block("source", "avic.test.source"),
                block("logic", "avic.test.logic"),
            ],
            connections: vec![wire("wire-1", "source", "logic")],
        };
        assert_eq!(registry.validate_graph(&graph), Ok(()));
    }

    #[test]
    fn graph_validator_rejects_dangling_endpoints_and_required_inputs() {
        let registry = graph_registry();
        let missing_wire = FbdGraph {
            blocks: vec![block("logic", "avic.test.logic")],
            connections: vec![],
        };
        assert_eq!(
            registry.validate_graph(&missing_wire),
            Err(GraphValidationError::RequiredInputUnconnected {
                block_id: "logic".into(),
                port_id: "in".into()
            })
        );
        // An unfinished engineering graph may receive this input later from
        // a Station Point binding; structural persistence must allow the draft.
        assert_eq!(registry.validate_graph_structure(&missing_wire), Ok(()));
        let external_inputs = BTreeSet::from([("logic".to_owned(), "in".to_owned())]);
        assert!(compile_graph(&registry, &missing_wire).is_err());
        assert!(
            compile_graph_with_external_inputs(&registry, &missing_wire, &external_inputs).is_ok()
        );
        let dangling = FbdGraph {
            blocks: vec![block("logic", "avic.test.logic")],
            connections: vec![wire("wire-1", "absent", "logic")],
        };
        assert_eq!(
            registry.validate_graph(&dangling),
            Err(GraphValidationError::UnknownSourceBlock("absent".into()))
        );
    }

    #[test]
    fn graph_validator_rejects_multiple_drivers_on_single_input() {
        let registry = graph_registry();
        let graph = FbdGraph {
            blocks: vec![
                block("source-a", "avic.test.source"),
                block("source-b", "avic.test.source"),
                block("logic", "avic.test.logic"),
            ],
            connections: vec![
                wire("wire-a", "source-a", "logic"),
                wire("wire-b", "source-b", "logic"),
            ],
        };
        assert_eq!(
            registry.validate_graph(&graph),
            Err(GraphValidationError::InputAlreadyConnected {
                block_id: "logic".into(),
                port_id: "in".into()
            })
        );
    }

    #[test]
    fn graph_validator_rejects_implicit_combinational_cycles() {
        let registry = graph_registry();
        let graph = FbdGraph {
            blocks: vec![block("a", "avic.test.logic"), block("b", "avic.test.logic")],
            connections: vec![wire("ab", "a", "b"), wire("ba", "b", "a")],
        };
        assert_eq!(
            registry.validate_graph(&graph),
            Err(GraphValidationError::CombinationalCycle)
        );
    }

    #[test]
    fn graph_validator_allows_feedback_only_through_registered_stateful_block() {
        let registry = graph_registry();
        let graph = FbdGraph {
            blocks: vec![
                block("logic", "avic.test.logic"),
                block("delay", "avic.test.delay"),
            ],
            connections: vec![
                wire("logic-to-delay", "logic", "delay"),
                wire("delay-to-logic", "delay", "logic"),
            ],
        };
        assert_eq!(registry.validate_graph(&graph), Ok(()));
    }

    #[test]
    fn graph_validator_rejects_unknown_block_type_version() {
        let registry = graph_registry();
        let graph = FbdGraph {
            blocks: vec![GraphBlock {
                id: "x".into(),
                type_id: "avic.unknown".into(),
                type_version: 7,
            }],
            connections: vec![],
        };
        assert!(matches!(
            registry.validate_graph(&graph),
            Err(GraphValidationError::UnknownBlockType { .. })
        ));
    }

    #[test]
    fn standard_logic_registry_contains_versioned_boolean_contracts() {
        let registry = standard_logic_block_registry().unwrap();
        for type_id in ["avic.logic.and", "avic.logic.or", "avic.logic.not"] {
            let descriptor = registry.get(type_id, 1).unwrap();
            assert!(!descriptor.stateful);
            assert_eq!(descriptor.validate(), Ok(()));
        }
        let delay = registry.get("avic.logic.delay", 1).unwrap();
        assert!(delay.stateful);
        assert_eq!(delay.validate(), Ok(()));
        assert!(registry.get("avic.logic.and", 2).is_none());
    }

    #[test]
    fn standard_logic_registry_rejects_duplicate_type_versions() {
        let mut registry = standard_logic_block_registry().unwrap();
        let duplicate = registry.get("avic.logic.and", 1).unwrap().clone();
        assert_eq!(
            registry.register(duplicate),
            Err(TypeSystemError::DuplicateBlockType {
                type_id: "avic.logic.and".into(),
                version: 1,
            })
        );
    }

    #[test]
    fn compiler_emits_deterministic_ir_for_reordered_graphs() {
        let registry = graph_registry();
        let first = FbdGraph {
            blocks: vec![
                block("source", "avic.test.source"),
                block("logic", "avic.test.logic"),
            ],
            connections: vec![wire("wire-1", "source", "logic")],
        };
        let reordered = FbdGraph {
            blocks: vec![
                block("logic", "avic.test.logic"),
                block("source", "avic.test.source"),
            ],
            connections: vec![wire("wire-1", "source", "logic")],
        };
        assert_eq!(
            compile_graph(&registry, &first),
            compile_graph(&registry, &reordered)
        );
        let ir = compile_graph(&registry, &first).unwrap();
        assert_eq!(ir.schema_version, FBD_IR_SCHEMA_VERSION);
        assert_eq!(ir.compiler_version, FBD_COMPILER_VERSION);
        assert_eq!(ir.combinational_order, vec!["source", "logic"]);
        assert!(ir.stateful_blocks.is_empty());
    }

    #[test]
    fn compiler_separates_stateful_feedback_boundaries() {
        let registry = graph_registry();
        let graph = FbdGraph {
            blocks: vec![
                block("logic", "avic.test.logic"),
                block("delay", "avic.test.delay"),
            ],
            connections: vec![
                wire("logic-to-delay", "logic", "delay"),
                wire("delay-to-logic", "delay", "logic"),
            ],
        };
        let ir = compile_graph(&registry, &graph).unwrap();
        assert_eq!(ir.combinational_order, vec!["logic"]);
        assert_eq!(ir.stateful_blocks, vec!["delay"]);
    }

    #[test]
    fn compiler_never_emits_ir_for_invalid_graphs() {
        let registry = graph_registry();
        let invalid = FbdGraph {
            blocks: vec![block("logic", "avic.test.logic")],
            connections: vec![],
        };
        assert!(matches!(
            compile_graph(&registry, &invalid),
            Err(CompileError::Graph(
                GraphValidationError::RequiredInputUnconnected { .. }
            ))
        ));
    }

    #[test]
    fn compiler_orders_ready_blocks_and_connections_by_stable_ids() {
        let mut registry = graph_registry();
        registry
            .register(BlockTypeDescriptor {
                type_id: "avic.test.logic.optional".into(),
                version: 1,
                stateful: false,
                ports: vec![
                    port(
                        "in",
                        PortDirection::Input,
                        ScalarType::Bool,
                        Unit::None,
                        Some(InputCardinality::OptionalSingle),
                    ),
                    port(
                        "out",
                        PortDirection::Output,
                        ScalarType::Bool,
                        Unit::None,
                        None,
                    ),
                ],
            })
            .unwrap();
        let graph = FbdGraph {
            blocks: vec![
                block("z-logic", "avic.test.logic.optional"),
                block("source", "avic.test.source"),
                block("a-logic", "avic.test.logic.optional"),
            ],
            connections: vec![
                wire("z-wire", "source", "z-logic"),
                wire("a-wire", "source", "a-logic"),
            ],
        };
        let ir = compile_graph(&registry, &graph).unwrap();
        assert_eq!(ir.combinational_order, vec!["source", "a-logic", "z-logic"]);
        assert_eq!(
            ir.connections
                .iter()
                .map(|wire| wire.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a-wire", "z-wire"]
        );
    }
}

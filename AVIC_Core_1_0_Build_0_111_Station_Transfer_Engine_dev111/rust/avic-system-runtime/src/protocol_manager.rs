//! Rust protocol-manager command boundary for source-verified, non-mutating discovery.
//!
//! Managers validate engineering intent and route approved protocol work to the
//! existing supervised C Worker. They do not implement BACnet/Modbus wire stacks.
//! Callers must perform AVIC authorization and audit admission before dispatch.

use crate::ipc::IpcEnvelope;
use crate::{SupervisorError, WorkerSupervisor};
use avic_engineering_core::bacnet_point_binding_contract::BacnetPointBinding;
use avic_engineering_core::modbus_mapping_contract::{ModbusMappingContract, ModbusPointMapping};
use avic_engineering_core::station_model::{
    DeviceOrigin, DiscoveryObservation as StationDiscoveryObservation, DriverInstance,
    IdentityEvidence, IdentityField, Point, PointOwner, ProtocolId, TransportBinding,
};
use avic_engineering_core::transactional_engineering_store::DiscoveryInboxBatch;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolManagerId {
    BacnetDevice,
    BacnetConfig,
    ModbusTcpDevice,
    ModbusRtuDevice,
    KnxDevice,
}

impl ProtocolManagerId {
    pub const fn stable_id(self) -> &'static str {
        match self {
            Self::BacnetDevice => "avic.bacnet.device-manager",
            Self::BacnetConfig => "avic.bacnet.config-manager",
            Self::ModbusTcpDevice => "avic.modbus-tcp.device-manager",
            Self::ModbusRtuDevice => "avic.modbus-async.device-manager",
            Self::KnxDevice => "avic.knx.device-manager",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscoveryRequest {
    BacnetIp {
        low_device_instance: u32,
        high_device_instance: u32,
        timeout_ms: u32,
        max_devices: u16,
    },
    ModbusTcp {
        unit_id: Option<u8>,
        function: u8,
        address: u16,
        count: u16,
    },
    ModbusRtu {
        unit_id: Option<u8>,
        function: u8,
        address: u16,
        count: u16,
    },
    KnxNetIp {
        timeout_ms: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveryReply {
    /// "discover_result" or "discover_error", as returned by the C Worker.
    pub worker_response_kind: String,
    /// Protocol-specific observation payload. The manager does not fabricate
    /// or silently promote observations into canonical Devices.
    pub payload: Value,
}

#[derive(Debug)]
pub enum ProtocolManagerError {
    UnsupportedManagerRequest,
    InvalidDiscoveryRequest,
    InvalidPointReadRequest,
    Worker(SupervisorError),
    InvalidWorkerResponse,
}

fn build_discovery_payload(
    manager: ProtocolManagerId,
    request: &DiscoveryRequest,
) -> Result<Value, ProtocolManagerError> {
    match (manager, request) {
        (
            ProtocolManagerId::BacnetDevice,
            DiscoveryRequest::BacnetIp {
                low_device_instance,
                high_device_instance,
                timeout_ms,
                max_devices,
            },
        ) if low_device_instance <= high_device_instance
            && *high_device_instance <= 4_194_303
            && (100..=10_000).contains(timeout_ms)
            && (1..=128).contains(max_devices) =>
        {
            Ok(json!({
                "low_device_instance": low_device_instance,
                "high_device_instance": high_device_instance,
                "timeout_ms": timeout_ms,
                "max_devices": max_devices
            }))
        }
        (ProtocolManagerId::KnxDevice, DiscoveryRequest::KnxNetIp { timeout_ms })
            if (1_000..=10_000).contains(timeout_ms) =>
        {
            Ok(json!({ "timeout_ms": timeout_ms }))
        }
        (
            ProtocolManagerId::ModbusTcpDevice,
            DiscoveryRequest::ModbusTcp {
                unit_id,
                function,
                address,
                count,
            },
        )
        | (
            ProtocolManagerId::ModbusRtuDevice,
            DiscoveryRequest::ModbusRtu {
                unit_id,
                function,
                address,
                count,
            },
        ) => {
            let max_count = if *function <= 2 { 2_000 } else { 125 };
            if unit_id.is_some_and(|unit| !(1..=247).contains(&unit))
                || !(1..=4).contains(function)
                || *count == 0
                || u32::from(*count) > max_count
                || u32::from(*address) + u32::from(*count) > 65_536
            {
                return Err(ProtocolManagerError::InvalidDiscoveryRequest);
            }
            let protocol = match manager {
                ProtocolManagerId::ModbusTcpDevice => "modbus-tcp",
                ProtocolManagerId::ModbusRtuDevice => "modbus-rtu",
                ProtocolManagerId::BacnetDevice
                | ProtocolManagerId::BacnetConfig
                | ProtocolManagerId::KnxDevice => {
                    return Err(ProtocolManagerError::UnsupportedManagerRequest)
                }
            };
            let mut payload = json!({
                "protocol": protocol,
                "function": function,
                "address": address,
                "count": count
            });
            if let Some(unit_id) = unit_id {
                payload["unit_ids"] = json!([unit_id]);
            }
            Ok(payload)
        }
        (ProtocolManagerId::BacnetDevice, DiscoveryRequest::BacnetIp { .. })
        | (ProtocolManagerId::KnxDevice, DiscoveryRequest::KnxNetIp { .. }) => {
            Err(ProtocolManagerError::InvalidDiscoveryRequest)
        }
        _ => Err(ProtocolManagerError::UnsupportedManagerRequest),
    }
}

/// A C Worker observation is evidence, not an approved Station Device.
/// Promotion into the canonical model requires a separate engineer-approved
/// transaction and identity/conflict checks.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveryObservation {
    pub id: String,
    pub source_driver_id: String,
    pub protocol: String,
    pub protocol_address: String,
    pub observed_at_unix_ms: u64,
    pub confidence_basis_points: u16,
    pub identity_evidence: Vec<Value>,
}

impl DiscoveryReply {
    /// Parse and validate the observation inbox payload without creating
    /// Devices or Points. BACnet/IP and Modbus observations are parsed against
    /// their exact protocol-specific C Worker response contracts.
    pub fn validated_observations(
        &self,
        expected_protocol: &str,
        expected_driver_id: &str,
    ) -> Result<Vec<DiscoveryObservation>, ProtocolManagerError> {
        if self.worker_response_kind != "discover_result"
            || expected_driver_id.trim().is_empty()
            || expected_driver_id.len() > 128
            || !matches!(expected_protocol, "bacnet" | "modbus" | "knx")
        {
            return Err(ProtocolManagerError::InvalidWorkerResponse);
        }
        let values = self
            .payload
            .get("observations")
            .and_then(Value::as_array)
            .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
        if values.len() > 128 {
            return Err(ProtocolManagerError::InvalidWorkerResponse);
        }
        let mut observations = Vec::with_capacity(values.len());
        for value in values {
            let object = value
                .as_object()
                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
            let allowed_fields = [
                "id",
                "source_driver_id",
                "protocol",
                "protocol_address",
                "observed_at_unix_ms",
                "confidence_basis_points",
                "identity_evidence",
            ];
            if object.len() != allowed_fields.len()
                || object
                    .keys()
                    .any(|key| !allowed_fields.contains(&key.as_str()))
            {
                return Err(ProtocolManagerError::InvalidWorkerResponse);
            }
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
            let source_driver_id = value
                .get("source_driver_id")
                .and_then(Value::as_str)
                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
            let protocol = value
                .get("protocol")
                .and_then(Value::as_str)
                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
            let protocol_address = value
                .get("protocol_address")
                .and_then(Value::as_str)
                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
            let observed_at_unix_ms = value
                .get("observed_at_unix_ms")
                .and_then(Value::as_u64)
                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
            let confidence = value
                .get("confidence_basis_points")
                .and_then(Value::as_u64)
                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
            let identity_evidence = value
                .get("identity_evidence")
                .and_then(Value::as_array)
                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
            if id.is_empty()
                || id.len() > 64
                || source_driver_id != expected_driver_id
                || protocol != expected_protocol
                || protocol_address.is_empty()
                || protocol_address.len() > 512
                || observed_at_unix_ms == 0
                || confidence > 10_000
                || identity_evidence.len() > 32
            {
                return Err(ProtocolManagerError::InvalidWorkerResponse);
            }
            observations.push(DiscoveryObservation {
                id: id.to_owned(),
                source_driver_id: source_driver_id.to_owned(),
                protocol: protocol.to_owned(),
                protocol_address: protocol_address.to_owned(),
                observed_at_unix_ms,
                confidence_basis_points: confidence as u16,
                identity_evidence: identity_evidence.clone(),
            });
        }
        Ok(observations)
    }

    /// Convert validated BACnet/Modbus Worker evidence into the canonical
    /// Station model. Unknown evidence fields are rejected rather than copied
    /// into the engineering document as untyped JSON.
    pub fn to_station_observations(
        &self,
        expected_protocol: &str,
        expected_driver_id: &str,
    ) -> Result<Vec<StationDiscoveryObservation>, ProtocolManagerError> {
        self.validated_observations(expected_protocol, expected_driver_id)?
            .into_iter()
            .map(|observation| {
                let identity_evidence = observation
                    .identity_evidence
                    .iter()
                    .map(|evidence| {
                        let object = evidence
                            .as_object()
                            .ok_or(ProtocolManagerError::InvalidWorkerResponse)?;
                        let allowed_fields = ["id", "field", "value", "source"];
                        if object.len() != allowed_fields.len()
                            || object
                                .keys()
                                .any(|key| !allowed_fields.contains(&key.as_str()))
                        {
                            return Err(ProtocolManagerError::InvalidWorkerResponse);
                        }
                        let field = match evidence.get("field").and_then(Value::as_str) {
                            Some("manufacturer") => IdentityField::Manufacturer,
                            Some("model") => IdentityField::Model,
                            Some("firmware") => IdentityField::Firmware,
                            Some("vendor_identifier") => IdentityField::VendorIdentifier,
                            Some("product_identifier") => IdentityField::ProductIdentifier,
                            Some("hardware_address") => IdentityField::HardwareAddress,
                            Some("serial_number") => IdentityField::SerialNumber,
                            Some("device_name") => IdentityField::DeviceName,
                            Some("object_identifier") => IdentityField::ObjectIdentifier,
                            _ => return Err(ProtocolManagerError::InvalidWorkerResponse),
                        };
                        Ok(IdentityEvidence {
                            id: evidence
                                .get("id")
                                .and_then(Value::as_str)
                                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?
                                .to_owned(),
                            field,
                            value: evidence
                                .get("value")
                                .and_then(Value::as_str)
                                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?
                                .to_owned(),
                            source: evidence
                                .get("source")
                                .and_then(Value::as_str)
                                .ok_or(ProtocolManagerError::InvalidWorkerResponse)?
                                .to_owned(),
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(StationDiscoveryObservation {
                    id: observation.id,
                    source_driver_id: observation.source_driver_id,
                    protocol: ProtocolId(observation.protocol),
                    protocol_address: observation.protocol_address,
                    // Worker payload cannot assert link provenance; trusted HostControl stamps it.
                    port_id: None,
                    origin: DeviceOrigin::Unknown,
                    observed_at_unix_ms: observation.observed_at_unix_ms,
                    confidence_basis_points: observation.confidence_basis_points,
                    identity_evidence,
                })
            })
            .collect()
    }
}

/// Build the exact revision-fenced inbox transaction from a validated C-worker
/// discovery reply. Persistence remains an explicit Station-store transaction;
/// this helper never mutates the canonical model or tree itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryInboxContext {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub expected_generation: String,
    pub expected_application_revision: u64,
    pub expected_document_revision: u64,
    pub expected_station_revision: u64,
}

/// Build the exact revision-fenced inbox transaction from a validated C-worker
/// discovery reply. Persistence remains an explicit Station-store transaction;
/// this helper never mutates the canonical model or tree itself.
pub fn discovery_inbox_batch(
    reply: &DiscoveryReply,
    expected_protocol: &str,
    expected_driver_id: &str,
    context: DiscoveryInboxContext,
) -> Result<DiscoveryInboxBatch, ProtocolManagerError> {
    let observations = reply.to_station_observations(expected_protocol, expected_driver_id)?;
    if observations.is_empty() {
        return Err(ProtocolManagerError::InvalidWorkerResponse);
    }
    Ok(DiscoveryInboxBatch {
        project_id: context.project_id,
        application_id: context.application_id,
        station_id: context.station_id,
        driver_id: expected_driver_id.to_owned(),
        protocol: expected_protocol.to_owned(),
        expected_generation: context.expected_generation,
        expected_application_revision: context.expected_application_revision,
        expected_document_revision: context.expected_document_revision,
        expected_station_revision: context.expected_station_revision,
        observations,
    })
}

/// Dispatch one read-only discovery job through the existing Rust Supervisor
/// to the exact registered C Worker. This method deliberately does not expose
/// field writes; BACnet and Modbus C Worker v1 report writes as disabled.
pub fn discover(
    supervisor: &mut WorkerSupervisor,
    manager: ProtocolManagerId,
    worker_id: &str,
    request: DiscoveryRequest,
    timeout: Duration,
) -> Result<DiscoveryReply, ProtocolManagerError> {
    if worker_id.trim().is_empty() || worker_id.len() > 128 {
        return Err(ProtocolManagerError::InvalidDiscoveryRequest);
    }
    let payload = build_discovery_payload(manager, &request)?;
    let frame = supervisor
        .request_worker_command(worker_id, "discover", payload, timeout)
        .map_err(ProtocolManagerError::Worker)?;
    let envelope =
        IpcEnvelope::parse(&frame).map_err(|_| ProtocolManagerError::InvalidWorkerResponse)?;
    if envelope.worker_id != worker_id
        || !matches!(envelope.kind.as_str(), "discover_result" | "discover_error")
    {
        return Err(ProtocolManagerError::InvalidWorkerResponse);
    }
    Ok(DiscoveryReply {
        worker_response_kind: envelope.kind,
        payload: envelope.payload,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointReadRequest {
    BacnetIp {
        host: String,
        device_instance: u32,
        object_type: u16,
        object_instance: u32,
        property_id: u32,
        array_index: Option<u32>,
        timeout_ms: u32,
    },
    ModbusTcp {
        host: String,
        port: u16,
        unit_id: u8,
        function: u8,
        address: u16,
        count: u16,
        timeout_ms: u32,
    },
}

fn build_point_read_payload(
    manager: ProtocolManagerId,
    request: &PointReadRequest,
) -> Result<Value, ProtocolManagerError> {
    match (manager, request) {
        (
            ProtocolManagerId::BacnetDevice,
            PointReadRequest::BacnetIp {
                host,
                device_instance,
                object_type,
                object_instance,
                property_id,
                array_index,
                timeout_ms,
            },
        ) if !host.trim().is_empty()
            && host.len() <= 253
            && *device_instance <= 4_194_303
            && *object_type <= 1_023
            && *object_instance <= 4_194_303
            && (100..=10_000).contains(timeout_ms) =>
        {
            let mut payload = json!({
                "host": host,
                "device_instance": device_instance,
                "object_type": object_type,
                "object_instance": object_instance,
                "property_id": property_id,
                "timeout_ms": timeout_ms
            });
            if let Some(index) = array_index {
                payload["array_index"] = json!(index);
            }
            Ok(payload)
        }
        (
            ProtocolManagerId::ModbusTcpDevice,
            PointReadRequest::ModbusTcp {
                host,
                port,
                unit_id,
                function,
                address,
                count,
                timeout_ms,
            },
        ) if !host.trim().is_empty()
            && host.len() <= 253
            && *port > 0
            && (1..=247).contains(unit_id)
            && (1..=4).contains(function)
            && *count > 0
            && (if *function <= 2 {
                *count <= 2_000
            } else {
                *count <= 125
            })
            && u32::from(*address) + u32::from(*count) <= 65_536
            && (50..=30_000).contains(timeout_ms) =>
        {
            Ok(json!({
                "protocol": "modbus-tcp",
                "host": host,
                "port": port,
                "unit_id": unit_id,
                "function": function,
                "address": address,
                "count": count,
                "timeout_ms": timeout_ms
            }))
        }
        _ => Err(ProtocolManagerError::InvalidPointReadRequest),
    }
}

/// Read-only BACnet configuration-object property request. Unlike a point
/// read, this path is explicitly marked as configuration traffic and never
/// enters Point Runtime telemetry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetConfigReadRequest {
    pub host: String,
    pub device_instance: u32,
    pub object_type: u16,
    pub object_instance: u32,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub timeout_ms: u32,
}

fn build_bacnet_config_read_payload(
    manager: ProtocolManagerId,
    request: &BacnetConfigReadRequest,
) -> Result<Value, ProtocolManagerError> {
    if manager != ProtocolManagerId::BacnetConfig
        || request.host.trim().is_empty()
        || request.host.len() > 253
        || request.device_instance > 4_194_303
        || request.object_type > 1_023
        || request.object_instance > 4_194_303
        || request.property_id > 8_191
        || !(100..=10_000).contains(&request.timeout_ms)
    {
        return Err(ProtocolManagerError::InvalidPointReadRequest);
    }
    let mut payload = json!({
        "host": request.host,
        "device_instance": request.device_instance,
        "object_type": request.object_type,
        "object_instance": request.object_instance,
        "property_id": request.property_id,
        "timeout_ms": request.timeout_ms,
        "purpose": "config"
    });
    if let Some(index) = request.array_index {
        payload["array_index"] = json!(index);
    }
    Ok(payload)
}

/// Dispatch one configuration property read through the existing BACnet C
/// worker. The response is a typed value only; no Point Runtime publication
/// or Station mutation occurs here. Caller must authorize and audit the read.
pub fn read_bacnet_config_property(
    supervisor: &mut WorkerSupervisor,
    worker_id: &str,
    request: BacnetConfigReadRequest,
    timeout: Duration,
) -> Result<DiscoveryReply, ProtocolManagerError> {
    if worker_id.trim().is_empty() || worker_id.len() > 128 {
        return Err(ProtocolManagerError::InvalidPointReadRequest);
    }
    let payload = build_bacnet_config_read_payload(ProtocolManagerId::BacnetConfig, &request)?;
    let frame = supervisor
        .request_worker_command(worker_id, "read", payload, timeout)
        .map_err(ProtocolManagerError::Worker)?;
    let envelope =
        IpcEnvelope::parse(&frame).map_err(|_| ProtocolManagerError::InvalidWorkerResponse)?;
    if envelope.worker_id != worker_id
        || !matches!(envelope.kind.as_str(), "read_result" | "read_error")
        || (envelope.kind == "read_result"
            && envelope
                .payload
                .get("telemetry_delivery")
                .and_then(Value::as_str)
                != Some("not_applicable"))
    {
        return Err(ProtocolManagerError::InvalidWorkerResponse);
    }
    Ok(DiscoveryReply {
        worker_response_kind: envelope.kind,
        payload: envelope.payload,
    })
}

/// Resolve a canonical Station Point into a protocol-specific C-worker read
/// request. No address is accepted from the UI: BACnet reads use the typed
/// source_binding stored on the Point; Modbus reads use a validated mapping.
pub fn point_read_request_for_station_point(
    protocol: &str,
    point: &Point,
    driver: &DriverInstance,
    timeout_ms: u32,
) -> Result<(ProtocolManagerId, PointReadRequest), ProtocolManagerError> {
    let (owner_driver_id, source_binding) = match &point.owner {
        PointOwner::Physical {
            driver_id,
            source_binding,
            ..
        } => (driver_id, source_binding),
        _ => return Err(ProtocolManagerError::InvalidPointReadRequest),
    };
    if owner_driver_id != &driver.id {
        return Err(ProtocolManagerError::InvalidPointReadRequest);
    }
    let (host, port) = match &driver.transport {
        TransportBinding::Ip { host, port } if !host.trim().is_empty() && *port > 0 => {
            (host.clone(), *port)
        }
        _ => return Err(ProtocolManagerError::InvalidPointReadRequest),
    };

    match protocol {
        "bacnet" | "bacnet-ip" => {
            let binding = BacnetPointBinding::decode(source_binding)
                .map_err(|_| ProtocolManagerError::InvalidPointReadRequest)?;
            binding
                .validate_for_point(
                    point,
                    match &point.owner {
                        PointOwner::Physical { network_id, .. } => network_id,
                        _ => return Err(ProtocolManagerError::InvalidPointReadRequest),
                    },
                    &driver.id,
                    match &point.owner {
                        PointOwner::Physical { device_id, .. } => device_id,
                        _ => return Err(ProtocolManagerError::InvalidPointReadRequest),
                    },
                )
                .map_err(|_| ProtocolManagerError::InvalidPointReadRequest)?;
            let _ = port; // BACnet/IP port is configured by the supervised worker profile.
            Ok((
                ProtocolManagerId::BacnetDevice,
                PointReadRequest::BacnetIp {
                    host,
                    device_instance: binding.device_instance,
                    object_type: binding.object_type,
                    object_instance: binding.object_instance,
                    property_id: binding.property_id,
                    array_index: binding.array_index,
                    timeout_ms,
                },
            ))
        }
        "modbus" | "modbus-tcp" => {
            let mapping = ModbusPointMapping::decode_source_binding(source_binding)
                .map_err(|_| ProtocolManagerError::InvalidPointReadRequest)?;
            if mapping.point_id != point.id {
                return Err(ProtocolManagerError::InvalidPointReadRequest);
            }
            ModbusMappingContract {
                schema_version:
                    avic_engineering_core::modbus_mapping_contract::MODBUS_MAPPING_SCHEMA_VERSION,
                mappings: vec![mapping.clone()],
            }
            .validate_against_station(std::slice::from_ref(point), &driver.id)
            .map_err(|_| ProtocolManagerError::InvalidPointReadRequest)?;
            let count = if mapping.physical.space.is_bit_space() {
                1
            } else {
                mapping.value_type.register_count()
            };
            Ok((
                ProtocolManagerId::ModbusTcpDevice,
                PointReadRequest::ModbusTcp {
                    host,
                    port,
                    unit_id: mapping.physical.unit_id,
                    function: mapping.physical.space.function_code(),
                    address: mapping.physical.pdu_address,
                    count,
                    timeout_ms,
                },
            ))
        }
        _ => Err(ProtocolManagerError::UnsupportedManagerRequest),
    }
}

/// Read a point/property through the already supervised protocol C Worker.
/// The Rust manager validates the typed request; the C Worker owns wire I/O.
/// AVIC authorization and audit admission remain mandatory before this call.
pub fn read_point(
    supervisor: &mut WorkerSupervisor,
    manager: ProtocolManagerId,
    worker_id: &str,
    request: PointReadRequest,
    timeout: Duration,
) -> Result<DiscoveryReply, ProtocolManagerError> {
    if worker_id.trim().is_empty() || worker_id.len() > 128 {
        return Err(ProtocolManagerError::InvalidPointReadRequest);
    }
    let payload = build_point_read_payload(manager, &request)?;
    let frame = supervisor
        .request_worker_command(worker_id, "read", payload, timeout)
        .map_err(ProtocolManagerError::Worker)?;
    let envelope =
        IpcEnvelope::parse(&frame).map_err(|_| ProtocolManagerError::InvalidWorkerResponse)?;
    if envelope.worker_id != worker_id
        || !matches!(envelope.kind.as_str(), "read_result" | "read_error")
    {
        return Err(ProtocolManagerError::InvalidWorkerResponse);
    }
    Ok(DiscoveryReply {
        worker_response_kind: envelope.kind,
        payload: envelope.payload,
    })
}

/// Execute a read for one canonical Station Point. The caller must complete
/// RBAC authorization and durable audit admission before invoking this method.
pub fn read_station_point(
    supervisor: &mut WorkerSupervisor,
    worker_id: &str,
    protocol: &str,
    point: &Point,
    driver: &DriverInstance,
    timeout_ms: u32,
) -> Result<DiscoveryReply, ProtocolManagerError> {
    let (manager, request) =
        point_read_request_for_station_point(protocol, point, driver, timeout_ms)?;
    let timeout = Duration::from_millis(u64::from(timeout_ms));
    read_point(supervisor, manager, worker_id, request, timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn physical_point(
        source_binding: String,
        scalar: avic_engineering_core::station_model::ScalarType,
    ) -> Point {
        Point {
            id: "point-1".into(),
            name: "Point 1".into(),
            revision: 1,
            value_type: avic_engineering_core::station_model::PointValueType {
                scalar,
                dimension: avic_engineering_core::station_model::UnitDimension::Dimensionless,
                unit_code: "1".into(),
            },
            direction: avic_engineering_core::station_model::PointDirection::Input,
            access: avic_engineering_core::station_model::PointAccess::ReadOnly,
            owner: PointOwner::Physical {
                network_id: "network-1".into(),
                driver_id: "driver-1".into(),
                device_id: "device-1".into(),
                source_binding,
            },
            quality_semantics:
                avic_engineering_core::station_model::QualitySemantics::ReportedBySource,
        }
    }

    fn ip_driver() -> DriverInstance {
        DriverInstance {
            id: "driver-1".into(),
            name: "Protocol Driver".into(),
            revision: 1,
            manifest_id: "driver-manifest".into(),
            manifest_version: 1,
            transport: TransportBinding::Ip {
                host: "192.0.2.10".into(),
                port: 47808,
            },
            devices: vec![],
        }
    }

    #[test]
    fn bacnet_config_read_is_separate_from_point_telemetry() {
        let request = BacnetConfigReadRequest {
            host: "192.0.2.10".into(),
            device_instance: 1201,
            object_type: 8,
            object_instance: 0,
            property_id: 76,
            array_index: Some(1),
            timeout_ms: 1_000,
        };
        assert_eq!(
            ProtocolManagerId::BacnetConfig.stable_id(),
            "avic.bacnet.config-manager"
        );
        let payload =
            build_bacnet_config_read_payload(ProtocolManagerId::BacnetConfig, &request).unwrap();
        assert_eq!(payload["purpose"], "config");
        assert_eq!(payload["property_id"], 76);
        assert_eq!(payload["array_index"], 1);
        assert!(
            build_bacnet_config_read_payload(ProtocolManagerId::ModbusTcpDevice, &request).is_err()
        );
        let mut invalid = request;
        invalid.property_id = 9_000;
        assert!(
            build_bacnet_config_read_payload(ProtocolManagerId::BacnetDevice, &invalid).is_err()
        );
    }

    #[test]
    fn station_bacnet_point_resolves_to_typed_worker_read() {
        let binding = BacnetPointBinding {
            device_instance: 1201,
            object_type: 0,
            object_instance: 7,
            property_id: 85,
            array_index: Some(0),
            data_type: avic_engineering_core::bacnet_point_binding_contract::BacnetDataType::Real,
        };
        let point = physical_point(
            binding.encode().unwrap(),
            avic_engineering_core::station_model::ScalarType::F32,
        );
        let (manager, request) =
            point_read_request_for_station_point("bacnet-ip", &point, &ip_driver(), 1_000).unwrap();
        assert_eq!(manager, ProtocolManagerId::BacnetDevice);
        assert!(matches!(
            request,
            PointReadRequest::BacnetIp {
                device_instance: 1201,
                object_type: 0,
                object_instance: 7,
                property_id: 85,
                array_index: Some(0),
                ..
            }
        ));
    }

    #[test]
    fn station_modbus_point_resolves_from_validated_mapping() {
        let mapping = ModbusPointMapping {
            point_id: "point-1".into(),
            physical: avic_engineering_core::modbus_mapping_contract::PhysicalAddress {
                unit_id: 7,
                space:
                    avic_engineering_core::modbus_mapping_contract::RegisterSpace::HoldingRegister,
                pdu_address: 100,
            },
            value_type: avic_engineering_core::modbus_mapping_contract::ModbusValueType::F32,
            byte_word_order:
                avic_engineering_core::modbus_mapping_contract::ByteWordOrder::BigEndian,
            bit_slice: None,
            scale: 1.0,
            offset: 0.0,
            poll_rate: avic_engineering_core::modbus_mapping_contract::PollRate::Normal,
        };
        let point = physical_point(
            mapping.encode_source_binding().unwrap(),
            avic_engineering_core::station_model::ScalarType::F32,
        );
        let (manager, request) =
            point_read_request_for_station_point("modbus-tcp", &point, &ip_driver(), 1_000)
                .unwrap();
        assert_eq!(manager, ProtocolManagerId::ModbusTcpDevice);
        assert!(matches!(
            request,
            PointReadRequest::ModbusTcp {
                unit_id: 7,
                function: 3,
                address: 100,
                count: 2,
                ..
            }
        ));
    }

    #[test]
    fn bacnet_manager_builds_bounded_who_is_request_for_dedicated_c_worker() {
        let payload = build_discovery_payload(
            ProtocolManagerId::BacnetDevice,
            &DiscoveryRequest::BacnetIp {
                low_device_instance: 0,
                high_device_instance: 4_194_303,
                timeout_ms: 1_000,
                max_devices: 128,
            },
        )
        .unwrap();
        assert_eq!(payload["low_device_instance"], 0);
        assert_eq!(payload["high_device_instance"], 4_194_303);
        assert_eq!(payload["timeout_ms"], 1_000);
        assert_eq!(payload["max_devices"], 128);
    }

    #[test]
    fn bacnet_manager_rejects_invalid_who_is_bounds() {
        assert!(matches!(
            build_discovery_payload(
                ProtocolManagerId::BacnetDevice,
                &DiscoveryRequest::BacnetIp {
                    low_device_instance: 100,
                    high_device_instance: 10,
                    timeout_ms: 1_000,
                    max_devices: 10,
                },
            ),
            Err(ProtocolManagerError::InvalidDiscoveryRequest)
        ));
    }

    #[test]
    fn modbus_tcp_manager_builds_bounded_unit_scoped_discovery_request() {
        let payload = build_discovery_payload(
            ProtocolManagerId::ModbusTcpDevice,
            &DiscoveryRequest::ModbusTcp {
                unit_id: Some(7),
                function: 3,
                address: 100,
                count: 125,
            },
        )
        .unwrap();
        assert_eq!(payload["protocol"], "modbus-tcp");
        assert_eq!(payload["unit_ids"], json!([7]));
        assert!(build_discovery_payload(
            ProtocolManagerId::ModbusTcpDevice,
            &DiscoveryRequest::ModbusTcp {
                unit_id: Some(0),
                function: 3,
                address: 100,
                count: 10,
            },
        )
        .is_err());
    }

    #[test]
    fn modbus_rtu_manager_uses_the_niagara_async_manager_identity() {
        assert_eq!(
            ProtocolManagerId::ModbusRtuDevice.stable_id(),
            "avic.modbus-async.device-manager"
        );
    }

    #[test]
    fn modbus_rtu_manager_builds_worker_native_probe() {
        let payload = build_discovery_payload(
            ProtocolManagerId::ModbusRtuDevice,
            &DiscoveryRequest::ModbusRtu {
                unit_id: Some(11),
                function: 3,
                address: 0,
                count: 10,
            },
        )
        .unwrap();
        assert_eq!(payload["protocol"], "modbus-rtu");
        assert_eq!(payload["unit_ids"], json!([11]));
    }

    #[test]
    fn manager_and_request_protocols_must_match() {
        assert!(matches!(
            build_discovery_payload(
                ProtocolManagerId::BacnetDevice,
                &DiscoveryRequest::ModbusTcp {
                    unit_id: Some(1),
                    function: 3,
                    address: 0,
                    count: 1,
                }
            ),
            Err(ProtocolManagerError::UnsupportedManagerRequest)
        ));
    }

    #[test]
    fn knx_core_search_request_and_results_use_station_discovery_contract() {
        let payload = build_discovery_payload(
            ProtocolManagerId::KnxDevice,
            &DiscoveryRequest::KnxNetIp { timeout_ms: 10_000 },
        )
        .unwrap();
        assert_eq!(payload["timeout_ms"], 10_000);
        assert!(build_discovery_payload(
            ProtocolManagerId::KnxDevice,
            &DiscoveryRequest::KnxNetIp { timeout_ms: 20_000 },
        )
        .is_err());

        let reply = DiscoveryReply {
            worker_response_kind: "discover_result".into(),
            payload: json!({
                "observations": [{
                    "id": "knx-observation-1",
                    "source_driver_id": "driver-knx",
                    "protocol": "knx",
                    "protocol_address": "192.0.2.20:3671/individual-address/0x1101/serial/010203040506",
                    "observed_at_unix_ms": 1_800_000_000_000u64,
                    "confidence_basis_points": 9_000,
                    "identity_evidence": [
                        {"id":"knx.mac_address","field":"hardware_address","value":"aabbccddeeff","source":"knxnetip.device_info_dib"},
                        {"id":"knx.serial_number","field":"serial_number","value":"010203040506","source":"knxnetip.device_info_dib"},
                        {"id":"knx.friendly_name","field":"device_name","value":"AHU Controller","source":"knxnetip.device_info_dib"}
                    ]
                }]
            }),
        };
        let observations = reply.to_station_observations("knx", "driver-knx").unwrap();
        assert_eq!(observations.len(), 1);
        assert_eq!(observations[0].protocol.0, "knx");
        assert_eq!(observations[0].identity_evidence.len(), 3);
        assert_eq!(
            observations[0].identity_evidence[0].field,
            IdentityField::HardwareAddress
        );
        assert_eq!(
            observations[0].identity_evidence[1].field,
            IdentityField::SerialNumber
        );
        assert_eq!(
            observations[0].identity_evidence[2].field,
            IdentityField::DeviceName
        );
        assert!(reply
            .to_station_observations("knx", "another-driver")
            .is_err());
    }

    #[test]
    fn discovery_observations_are_validated_and_not_promoted_to_devices() {
        let reply = DiscoveryReply {
            worker_response_kind: "discover_result".into(),
            payload: json!({
                "observations": [{
                    "id": "obs-1",
                    "source_driver_id": "driver-1",
                    "protocol": "modbus",
                    "protocol_address": "192.0.2.10:502/unit/7",
                    "observed_at_unix_ms": 1_800_000_000_000u64,
                    "confidence_basis_points": 9_000,
                    "identity_evidence": []
                }]
            }),
        };
        let observations = reply.validated_observations("modbus", "driver-1").unwrap();
        assert_eq!(observations.len(), 1);
        assert_eq!(observations[0].confidence_basis_points, 9_000);
        assert!(reply.validated_observations("bacnet", "driver-1").is_err());
        assert!(reply
            .validated_observations("modbus", "another-driver")
            .is_err());
    }

    #[test]
    fn validated_worker_discovery_builds_revision_fenced_station_inbox_batch() {
        let reply = DiscoveryReply {
            worker_response_kind: "discover_result".into(),
            payload: json!({
                "observations": [{
                    "id": "obs-bacnet-1",
                    "source_driver_id": "driver-bacnet",
                    "protocol": "bacnet",
                    "protocol_address": "192.0.2.30:47808/device-instance/42",
                    "observed_at_unix_ms": 1_800_000_000_000u64,
                    "confidence_basis_points": 9_000,
                    "identity_evidence": []
                }]
            }),
        };
        let batch = discovery_inbox_batch(
            &reply,
            "bacnet",
            "driver-bacnet",
            DiscoveryInboxContext {
                project_id: "project-1".into(),
                application_id: "application-1".into(),
                station_id: "station-1".into(),
                expected_generation: "generation-7".into(),
                expected_application_revision: 11,
                expected_document_revision: 12,
                expected_station_revision: 13,
            },
        )
        .unwrap();
        assert_eq!(batch.project_id, "project-1");
        assert_eq!(batch.driver_id, "driver-bacnet");
        assert_eq!(batch.expected_generation, "generation-7");
        assert_eq!(batch.expected_application_revision, 11);
        assert_eq!(batch.expected_document_revision, 12);
        assert_eq!(batch.expected_station_revision, 13);
        assert_eq!(batch.observations.len(), 1);
        assert_eq!(batch.observations[0].origin, DeviceOrigin::Unknown);
    }

    #[test]
    fn bacnet_who_is_observation_converts_vendor_evidence_to_station_model() {
        let reply = DiscoveryReply {
            worker_response_kind: "discover_result".into(),
            payload: json!({
                "observations": [{
                    "id": "obs-bacnet-1",
                    "source_driver_id": "driver-bacnet",
                    "protocol": "bacnet",
                    "protocol_address": "192.0.2.30:47808/device-instance/42",
                    "observed_at_unix_ms": 1_800_000_000_000u64,
                    "confidence_basis_points": 9_000,
                    "identity_evidence": [{
                        "id": "bacnet.vendor_id",
                        "field": "vendor_identifier",
                        "value": "5",
                        "source": "bacnet.i_am"
                    }]
                }]
            }),
        };
        let canonical = reply
            .to_station_observations("bacnet", "driver-bacnet")
            .unwrap();
        assert_eq!(canonical.len(), 1);
        assert_eq!(canonical[0].protocol.0, "bacnet");
        assert_eq!(
            canonical[0].identity_evidence[0].field,
            IdentityField::VendorIdentifier
        );
        assert_eq!(canonical[0].identity_evidence[0].value, "5");
    }

    #[test]
    fn modbus_discovery_converts_to_canonical_station_observation() {
        let reply = DiscoveryReply {
            worker_response_kind: "discover_result".into(),
            payload: json!({
                "observations": [{
                    "id": "obs-modbus-1",
                    "source_driver_id": "driver-1",
                    "protocol": "modbus",
                    "protocol_address": "192.0.2.10:502/unit/7",
                    "observed_at_unix_ms": 1_800_000_000_000u64,
                    "confidence_basis_points": 5_000,
                    "identity_evidence": []
                }]
            }),
        };
        let canonical = reply.to_station_observations("modbus", "driver-1").unwrap();
        assert_eq!(canonical.len(), 1);
        assert_eq!(canonical[0].protocol.0, "modbus");
        assert_eq!(canonical[0].source_driver_id, "driver-1");
        assert!(canonical[0].identity_evidence.is_empty());
    }

    #[test]
    fn discovery_identity_evidence_rejects_unknown_fields() {
        let reply = DiscoveryReply {
            worker_response_kind: "discover_result".into(),
            payload: json!({
                "observations": [{
                    "id": "obs-bacnet-1",
                    "source_driver_id": "driver-bacnet",
                    "protocol": "bacnet",
                    "protocol_address": "192.0.2.30:47808/device-instance/42",
                    "observed_at_unix_ms": 1_800_000_000_000u64,
                    "confidence_basis_points": 9_000,
                    "identity_evidence": [{
                        "id": "bacnet.vendor_id",
                        "field": "vendor_identifier",
                        "value": "5",
                        "source": "bacnet.i_am",
                        "untrusted_extra": true
                    }]
                }]
            }),
        };
        assert!(reply
            .to_station_observations("bacnet", "driver-bacnet")
            .is_err());
    }

    #[test]
    fn discovery_observation_rejects_extra_worker_fields() {
        let reply = DiscoveryReply {
            worker_response_kind: "discover_result".into(),
            payload: json!({
                "observations": [{
                    "id": "obs-1",
                    "source_driver_id": "driver-1",
                    "protocol": "modbus",
                    "protocol_address": "192.0.2.10:502/unit/7",
                    "observed_at_unix_ms": 1_800_000_000_000u64,
                    "confidence_basis_points": 5_000,
                    "identity_evidence": [],
                    "origin": "real_device"
                }]
            }),
        };
        assert!(reply.validated_observations("modbus", "driver-1").is_err());
    }

    #[test]
    fn discovery_observation_rejects_worker_scope_mismatch() {
        let reply = DiscoveryReply {
            worker_response_kind: "discover_result".into(),
            payload: json!({
                "observations": [{
                    "id": "obs-1",
                    "source_driver_id": "unexpected-driver",
                    "protocol": "modbus",
                    "protocol_address": "192.0.2.20:502/unit/7",
                    "observed_at_unix_ms": 1_800_000_000_000u64,
                    "confidence_basis_points": 5_000,
                    "identity_evidence": []
                }]
            }),
        };
        assert!(reply.validated_observations("modbus", "driver-1").is_err());
    }

    #[test]
    fn bacnet_point_read_is_typed_and_bounded_for_existing_c_worker() {
        let payload = build_point_read_payload(
            ProtocolManagerId::BacnetDevice,
            &PointReadRequest::BacnetIp {
                host: "192.0.2.10".into(),
                device_instance: 42,
                object_type: 8,
                object_instance: 3,
                property_id: 85,
                array_index: Some(1),
                timeout_ms: 1_000,
            },
        )
        .unwrap();
        assert_eq!(payload["host"], "192.0.2.10");
        assert_eq!(payload["array_index"], 1);
        assert!(build_point_read_payload(
            ProtocolManagerId::BacnetDevice,
            &PointReadRequest::BacnetIp {
                host: "192.0.2.10".into(),
                device_instance: 42,
                object_type: 8,
                object_instance: 3,
                property_id: 85,
                array_index: None,
                timeout_ms: 10,
            },
        )
        .is_err());
    }

    #[test]
    fn modbus_tcp_point_read_matches_existing_c_worker_payload() {
        let payload = build_point_read_payload(
            ProtocolManagerId::ModbusTcpDevice,
            &PointReadRequest::ModbusTcp {
                host: "192.0.2.20".into(),
                port: 502,
                unit_id: 7,
                function: 3,
                address: 100,
                count: 2,
                timeout_ms: 1_000,
            },
        )
        .unwrap();
        assert_eq!(payload["protocol"], "modbus-tcp");
        assert_eq!(payload["port"], 502);
        assert_eq!(payload["unit_id"], 7);
        assert!(build_point_read_payload(
            ProtocolManagerId::ModbusTcpDevice,
            &PointReadRequest::ModbusTcp {
                host: "192.0.2.20".into(),
                port: 0,
                unit_id: 7,
                function: 3,
                address: 100,
                count: 2,
                timeout_ms: 1_000,
            },
        )
        .is_err());
    }

    #[test]
    fn point_read_manager_and_worker_protocol_must_match() {
        assert!(matches!(
            build_point_read_payload(
                ProtocolManagerId::BacnetDevice,
                &PointReadRequest::ModbusTcp {
                    host: "192.0.2.20".into(),
                    port: 502,
                    unit_id: 1,
                    function: 3,
                    address: 0,
                    count: 1,
                    timeout_ms: 1_000,
                }
            ),
            Err(ProtocolManagerError::InvalidPointReadRequest)
        ));
    }
}

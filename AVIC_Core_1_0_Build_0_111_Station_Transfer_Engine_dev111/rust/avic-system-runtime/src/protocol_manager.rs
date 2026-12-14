//! Rust protocol-manager command boundary for source-verified, non-mutating discovery.
//!
//! Managers validate engineering intent and route approved protocol work to the
//! existing supervised C Worker. They do not implement BACnet/Modbus wire stacks.
//! Callers must perform AVIC authorization and audit admission before dispatch.

use crate::ipc::IpcEnvelope;
use crate::{SupervisorError, WorkerSupervisor};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolManagerId {
    BacnetDevice,
    ModbusTcpDevice,
}

impl ProtocolManagerId {
    pub const fn stable_id(self) -> &'static str {
        match self {
            Self::BacnetDevice => "avic.bacnet.device-manager",
            Self::ModbusTcpDevice => "avic.modbus-tcp.device-manager",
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
        unit_ids: Vec<u8>,
        function: u8,
        address: u16,
        count: u16,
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
        (
            ProtocolManagerId::ModbusTcpDevice,
            DiscoveryRequest::ModbusTcp {
                unit_ids,
                function,
                address,
                count,
            },
        ) => {
            let max_count = if *function <= 2 { 2_000 } else { 125 };
            let mut seen = std::collections::BTreeSet::new();
            if unit_ids.is_empty()
                || unit_ids.len() > 247
                || unit_ids.iter().any(|unit| *unit == 0 || !seen.insert(*unit))
                || !(1..=4).contains(function)
                || *count == 0
                || u32::from(*count) > max_count
                || u32::from(*address) + u32::from(*count) > 65_536
            {
                return Err(ProtocolManagerError::InvalidDiscoveryRequest);
            }
            Ok(json!({
                "protocol": "modbus-tcp",
                "unit_ids": unit_ids,
                "function": function,
                "address": address,
                "count": count
            }))
        }
        _ => Err(ProtocolManagerError::UnsupportedManagerRequest),
    }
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
        || !matches!(
            envelope.kind.as_str(),
            "discover_result" | "discover_error"
        )
    {
        return Err(ProtocolManagerError::InvalidWorkerResponse);
    }
    Ok(DiscoveryReply {
        worker_response_kind: envelope.kind,
        payload: envelope.payload,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bacnet_manager_builds_only_bounded_who_is_discovery_request() {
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
        assert_eq!(payload["timeout_ms"], 1_000);
        assert!(build_discovery_payload(
            ProtocolManagerId::BacnetDevice,
            &DiscoveryRequest::BacnetIp {
                low_device_instance: 10,
                high_device_instance: 9,
                timeout_ms: 1_000,
                max_devices: 10,
            },
        )
        .is_err());
    }

    #[test]
    fn modbus_tcp_manager_builds_bounded_unit_scoped_discovery_request() {
        let payload = build_discovery_payload(
            ProtocolManagerId::ModbusTcpDevice,
            &DiscoveryRequest::ModbusTcp {
                unit_ids: vec![1, 7],
                function: 3,
                address: 100,
                count: 125,
            },
        )
        .unwrap();
        assert_eq!(payload["protocol"], "modbus-tcp");
        assert_eq!(payload["unit_ids"], json!([1, 7]));
        assert!(build_discovery_payload(
            ProtocolManagerId::ModbusTcpDevice,
            &DiscoveryRequest::ModbusTcp {
                unit_ids: vec![1, 1],
                function: 3,
                address: 100,
                count: 10,
            },
        )
        .is_err());
    }

    #[test]
    fn manager_and_request_protocols_must_match() {
        assert!(matches!(
            build_discovery_payload(
                ProtocolManagerId::BacnetDevice,
                &DiscoveryRequest::ModbusTcp {
                    unit_ids: vec![1],
                    function: 3,
                    address: 0,
                    count: 1,
                }
            ),
            Err(ProtocolManagerError::UnsupportedManagerRequest)
        ));
    }
}

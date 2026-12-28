//! Niagara BModbusClientPollGroup.poll() execution contract.
//! Separates scheduling decisions from the Rust transport and Station callbacks.

use crate::enums::RegisterKind;
use crate::runtime::{build_register_read_plan_with_buffer, build_status_read_plan, ClientReadError, ClientWireMode, ReadChunk};
use crate::protocol::ReadRequest;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePollWork {
    pub enabled: bool,
    pub device_attached: bool,
    pub register_kind: RegisterKind,
    pub start_address: u32,
    pub consecutive_points: u16,
    pub read_group_size: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollGroupItem {
    Device(DevicePollWork),
    PointProxy { proxy_id: u64 },
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollGroupAction {
    Noop,
    ReadRegisters { function_code: u8, start_address: u32, quantity: u16, read_group_size: u16 },
    ReadStatus { function_code: u8, start_address: u32, quantity: u16 },
    EmptyDevicePoll { response_buffer_bytes: usize },
    DeliverDevicePollToProxies,
    ReadUnsubscribedProxy { proxy_id: u64 },
    ReadAllUnsubscribedProxies,
    PollPointProxy { proxy_id: u64 },
    LogDeviceTimeout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollGroupError {
    InvalidQuantity,
    InvalidRegisterKind,
}

/// Mirrors Niagara's branch ordering:
/// - disabled device poll entry returns immediately;
/// - missing device sends readUnsubscribed to each subscribed proxy;
/// - attached device polls FC04/03 in register groups and FC01/02 status spans;
/// - after a successful device read, the poll result is delivered to every proxy;
/// - device poll exceptions are logged and swallowed;
/// - standalone proxy poll entries call proxy.poll().
pub fn plan_poll_group(item: &PollGroupItem) -> Result<Vec<PollGroupAction>, PollGroupError> {
    match item {
        PollGroupItem::Unsupported => Ok(vec![PollGroupAction::Noop]),
        PollGroupItem::PointProxy { proxy_id } =>
            Ok(vec![PollGroupAction::PollPointProxy { proxy_id: *proxy_id }]),
        PollGroupItem::Device(work) if !work.enabled => Ok(vec![PollGroupAction::Noop]),
        PollGroupItem::Device(work) if !work.device_attached =>
            Ok(vec![PollGroupAction::ReadAllUnsubscribedProxies]),
        PollGroupItem::Device(work) => {
            if work.consecutive_points == 0 {
                let response_buffer_bytes = match work.register_kind {
                    RegisterKind::HoldingRegister | RegisterKind::InputRegister => {
                        if work.read_group_size == 0 {
                            // Java divides by readGroupSize before checking
                            // zero points; the poll-group boundary logs timeout.
                            return Ok(vec![PollGroupAction::LogDeviceTimeout]);
                        }
                        usize::from(work.read_group_size).saturating_mul(2)
                    }
                    RegisterKind::DiscreteCoil | RegisterKind::DiscreteInput => 0,
                };
                return Ok(vec![
                    PollGroupAction::EmptyDevicePoll { response_buffer_bytes },
                    PollGroupAction::DeliverDevicePollToProxies,
                ]);
            }
            let action = match work.register_kind {
                RegisterKind::HoldingRegister | RegisterKind::InputRegister => {
                    if work.read_group_size == 0 {
                        // BModbusClientDevice.readRegisters divides by the
                        // group size; Niagara catches this at poll() boundary.
                        return Ok(vec![PollGroupAction::LogDeviceTimeout]);
                    }
                    PollGroupAction::ReadRegisters {
                        function_code: work.register_kind.function_code(),
                        start_address: work.start_address,
                        quantity: work.consecutive_points,
                        read_group_size: work.read_group_size,
                    }
                }
                RegisterKind::DiscreteCoil | RegisterKind::DiscreteInput =>
                    PollGroupAction::ReadStatus {
                        function_code: work.register_kind.function_code(),
                        start_address: work.start_address,
                        quantity: work.consecutive_points,
                    },
            };
            Ok(vec![action, PollGroupAction::DeliverDevicePollToProxies])
        }
    }
}

/// Materialize the missing-device branch for the actual subscribed proxy set.
pub fn plan_unsubscribed_proxy_reads(proxy_ids: &[u64]) -> Vec<PollGroupAction> {
    proxy_ids.iter().map(|proxy_id| PollGroupAction::ReadUnsubscribedProxy { proxy_id: *proxy_id }).collect()
}

/// Niagara catches device poll exceptions at the group boundary, logs timeout,
/// and does not deliver stale byte arrays as a successful device poll.
pub fn plan_poll_failure() -> PollGroupAction { PollGroupAction::LogDeviceTimeout }

/// Niagara BModbusProxyExt.poll(): build an individual read when the proxy
/// is not covered by an active device Poll Config span. The result is queued
/// through the same Station TCP/serial session as grouped reads.
pub fn plan_unsubscribed_proxy_read(
    proxy_id: u64,
    config: &crate::runtime::ClientProxyConfig,
    mode: ClientWireMode,
    unit_id: u8,
) -> Result<PollGroupTransportPlan, PollGroupTransportError> {
    if !config.valid_address || config.register_count == 0 {
        return Err(PollGroupTransportError::Scheduler(PollGroupError::InvalidQuantity));
    }
    let (function_code, requests, buffer_bytes) = match config.register_kind {
        crate::runtime::PollRegisterKind::HoldingRegister
        | crate::runtime::PollRegisterKind::InputRegister => {
            let function_code = if config.register_kind == crate::runtime::PollRegisterKind::HoldingRegister { 3 } else { 4 };
            let plan = build_register_read_plan_with_buffer(
                function_code, config.absolute_address, config.register_count,
                config.register_count, mode,
            )?;
            (function_code, plan.chunks, Some(plan.response_buffer_bytes))
        }
        crate::runtime::PollRegisterKind::DiscreteCoil
        | crate::runtime::PollRegisterKind::DiscreteInput => {
            let function_code = if config.register_kind == crate::runtime::PollRegisterKind::DiscreteCoil { 1 } else { 2 };
            (function_code, build_status_read_plan(
                function_code, config.absolute_address, config.register_count, mode,
            )?, None)
        }
    };
    let wire_requests = requests.iter().map(|chunk| {
        let address = u16::try_from(chunk.start_address).map_err(|_| ClientReadError::AddressOverflow)?;
        Ok(ReadRequest::new(unit_id, chunk.function_code, address, chunk.quantity))
    }).collect::<Result<Vec<_>, ClientReadError>>()?;
    let action = if function_code == 3 || function_code == 4 {
        PollGroupAction::ReadRegisters {
            function_code, start_address: config.absolute_address,
            quantity: config.register_count, read_group_size: config.register_count,
        }
    } else {
        PollGroupAction::ReadStatus {
            function_code, start_address: config.absolute_address,
            quantity: config.register_count,
        }
    };
    Ok(PollGroupTransportPlan {
        actions: vec![PollGroupAction::ReadUnsubscribedProxy { proxy_id }, action,
            PollGroupAction::PollPointProxy { proxy_id }],
        requests, wire_requests, register_response_buffer_bytes: buffer_bytes,
    })
}

/// Fully materialized poll work handed to a transport session. The scheduler
/// decides Niagara's group-level branch; the protocol planner expands each
/// device span into exact Modbus requests for the selected wire mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollGroupTransportPlan {
    pub actions: Vec<PollGroupAction>,
    pub requests: Vec<ReadChunk>,
    /// Ready-to-queue Modbus PDUs for TCP or serial client sessions.
    pub wire_requests: Vec<ReadRequest>,
    pub register_response_buffer_bytes: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollGroupTransportError {
    Scheduler(PollGroupError),
    Protocol(ClientReadError),
}

impl From<PollGroupError> for PollGroupTransportError {
    fn from(value: PollGroupError) -> Self { Self::Scheduler(value) }
}
impl From<ClientReadError> for PollGroupTransportError {
    fn from(value: ClientReadError) -> Self { Self::Protocol(value) }
}

/// Join BModbusClientPollGroup.poll() with BModbusClientDevice.readRegisters()
/// / readStatusRegisters(). It emits ready-to-queue ReadRequest PDUs for the
/// TCP/serial session; no OS socket or COM handle is opened in this crate.
pub fn plan_poll_group_transport(
    item: &PollGroupItem, mode: ClientWireMode, unit_id: u8,
) -> Result<PollGroupTransportPlan, PollGroupTransportError> {
    let actions = plan_poll_group(item)?;
    let mut requests = Vec::new();
    let mut register_response_buffer_bytes = None;
    for action in &actions {
        match action {
            PollGroupAction::ReadRegisters {
                function_code, start_address, quantity, read_group_size,
            } => {
                let plan = build_register_read_plan_with_buffer(
                    *function_code, *start_address, *quantity, *read_group_size, mode,
                )?;
                if register_response_buffer_bytes.replace(plan.response_buffer_bytes).is_some() {
                    return Err(PollGroupTransportError::Scheduler(PollGroupError::InvalidQuantity));
                }
                requests.extend(plan.chunks);
            }
            PollGroupAction::ReadStatus { function_code, start_address, quantity } => {
                requests.extend(build_status_read_plan(
                    *function_code, *start_address, *quantity, mode,
                )?);
            }
            PollGroupAction::EmptyDevicePoll { response_buffer_bytes } => {
                register_response_buffer_bytes = Some(*response_buffer_bytes);
            }
            _ => {}
        }
    }
    let wire_requests = requests.iter().map(|chunk| {
        let address = u16::try_from(chunk.start_address).map_err(|_| ClientReadError::AddressOverflow)?;
        Ok(ReadRequest::new(unit_id, chunk.function_code, address, chunk.quantity))
    }).collect::<Result<Vec<_>, ClientReadError>>()?;
    Ok(PollGroupTransportPlan { actions, requests, wire_requests, register_response_buffer_bytes })
}


#[cfg(test)]
mod individual_proxy_poll_tests {
    use super::*;
    use crate::runtime::{ClientProxyConfig, PollRegisterKind};

    #[test]
    fn individual_proxy_poll_builds_register_and_status_requests() {
        let register = ClientProxyConfig {
            point_id: "ai-1".into(), register_kind: PollRegisterKind::InputRegister,
            absolute_address: 12, register_count: 2, writable: false, valid_address: true,
        };
        let plan = plan_unsubscribed_proxy_read(7, &register, ClientWireMode::TcpOrRtu, 4).unwrap();
        assert_eq!(plan.actions[0], PollGroupAction::ReadUnsubscribedProxy { proxy_id: 7 });
        assert_eq!(plan.wire_requests.len(), 1);
        assert_eq!(plan.wire_requests[0].function_code, 4);
        assert_eq!(plan.wire_requests[0].start_address, 12);
        assert_eq!(plan.wire_requests[0].quantity, 2);
        assert_eq!(plan.register_response_buffer_bytes, Some(4));

        let discrete = ClientProxyConfig {
            point_id: "di-1".into(), register_kind: PollRegisterKind::DiscreteInput,
            absolute_address: 31, register_count: 9, writable: false, valid_address: true,
        };
        let plan = plan_unsubscribed_proxy_read(8, &discrete, ClientWireMode::TcpOrRtu, 9).unwrap();
        assert_eq!(plan.wire_requests.len(), 1);
        assert_eq!(plan.wire_requests[0].function_code, 2);
        assert_eq!(plan.wire_requests[0].start_address, 31);
        assert_eq!(plan.wire_requests[0].quantity, 9);
        assert_eq!(plan.register_response_buffer_bytes, None);
    }

    #[test]
    fn individual_proxy_poll_rejects_invalid_address_or_zero_width() {
        let invalid = ClientProxyConfig {
            point_id: "bad".into(), register_kind: PollRegisterKind::HoldingRegister,
            absolute_address: 0, register_count: 1, writable: false, valid_address: false,
        };
        assert_eq!(plan_unsubscribed_proxy_read(1, &invalid, ClientWireMode::TcpOrRtu, 1).unwrap_err(),
            PollGroupTransportError::Scheduler(PollGroupError::InvalidQuantity));
        let empty = ClientProxyConfig { valid_address: true, register_count: 0, ..invalid };
        assert_eq!(plan_unsubscribed_proxy_read(1, &empty, ClientWireMode::TcpOrRtu, 1).unwrap_err(),
            PollGroupTransportError::Scheduler(PollGroupError::InvalidQuantity));
    }
}

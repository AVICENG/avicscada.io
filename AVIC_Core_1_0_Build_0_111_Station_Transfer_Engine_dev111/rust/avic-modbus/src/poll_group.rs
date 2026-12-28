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

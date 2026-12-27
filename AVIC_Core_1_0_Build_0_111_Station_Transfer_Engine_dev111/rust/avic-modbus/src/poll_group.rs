//! Niagara BModbusClientPollGroup.poll() execution contract.
//! Separates scheduling decisions from the Rust transport and Station callbacks.

use crate::enums::RegisterKind;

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
            if work.consecutive_points == 0 { return Err(PollGroupError::InvalidQuantity); }
            let action = match work.register_kind {
                RegisterKind::HoldingRegister | RegisterKind::InputRegister => {
                    if work.read_group_size == 0 { return Err(PollGroupError::InvalidQuantity); }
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

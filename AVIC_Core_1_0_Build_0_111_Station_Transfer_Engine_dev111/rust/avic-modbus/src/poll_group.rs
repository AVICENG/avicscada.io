//! Niagara BModbusClientPollGroup.poll() execution contract.
//! Separates scheduling decisions from the Rust transport and Station callbacks.

use crate::enums::RegisterKind;

const MAX_REGISTER_READ: u16 = 125;
const MAX_BIT_READ: u16 = 2_000;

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
    AddressOverflow,
}

/// Split a Niagara device poll span into legal Modbus requests. Niagara's
/// readGroupSize is a maximum batch size, not merely descriptive metadata:
/// register reads are bounded by FC03/FC04's 125-register limit and bit reads
/// by FC01/FC02's 2,000-bit limit. Every chunk retains its absolute address.
fn plan_device_reads(work: &DevicePollWork) -> Result<Vec<PollGroupAction>, PollGroupError> {
    if work.consecutive_points == 0 { return Err(PollGroupError::InvalidQuantity); }

    let (function_code, chunk_size, registers) = match work.register_kind {
        RegisterKind::HoldingRegister | RegisterKind::InputRegister => {
            if work.read_group_size == 0 { return Err(PollGroupError::InvalidQuantity); }
            (work.register_kind.function_code(), work.read_group_size.min(MAX_REGISTER_READ), true)
        }
        RegisterKind::DiscreteCoil | RegisterKind::DiscreteInput =>
            (work.register_kind.function_code(), MAX_BIT_READ, false),
    };

    let mut actions = Vec::new();
    let mut offset = 0u32;
    let total = u32::from(work.consecutive_points);
    let end = work.start_address.checked_add(total).ok_or(PollGroupError::AddressOverflow)?;
    if end > u32::from(u16::MAX) + 1 { return Err(PollGroupError::AddressOverflow); }
    while offset < total {
        let address = work.start_address.checked_add(offset).ok_or(PollGroupError::AddressOverflow)?;
        let remaining = (total - offset) as u16;
        let quantity = remaining.min(chunk_size);
        if registers {
            actions.push(PollGroupAction::ReadRegisters {
                function_code, start_address: address, quantity, read_group_size: work.read_group_size,
            });
        } else {
            actions.push(PollGroupAction::ReadStatus {
                function_code, start_address: address, quantity,
            });
        }
        offset = offset.checked_add(u32::from(quantity)).ok_or(PollGroupError::AddressOverflow)?;
    }
    Ok(actions)
}

/// Mirrors Niagara's branch ordering:
/// - disabled device poll entry returns immediately;
/// - missing device sends readUnsubscribed to each subscribed proxy;
/// - attached device polls FC04/03 in register groups and FC01/02 status spans;
/// - after all successful device reads, the poll result is delivered to every proxy;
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
            let mut actions = plan_device_reads(work)?;
            actions.push(PollGroupAction::DeliverDevicePollToProxies);
            Ok(actions)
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

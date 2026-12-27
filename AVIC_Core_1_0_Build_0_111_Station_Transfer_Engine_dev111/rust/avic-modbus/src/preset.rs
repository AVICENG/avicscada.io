//! Niagara BModbusClientPresetCoils/PresetRegisters write planning.
//! Network flags select single-write vs multiple-write function codes.

use crate::profiles::TcpClientNetworkConfig;
use crate::protocol::{constants, WriteRequest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetPlanError {
    Empty,
    RegisterDataNotWordAligned(usize),
    AddressOverflow,
}

pub fn build_coil_preset_requests(
    unit_id: u8,
    start_address: u16,
    values: &[bool],
    config: &TcpClientNetworkConfig,
) -> Result<Vec<WriteRequest>, PresetPlanError> {
    if values.is_empty() { return Err(PresetPlanError::Empty); }
    let last_offset = u16::try_from(values.len() - 1).map_err(|_| PresetPlanError::AddressOverflow)?;
    start_address.checked_add(last_offset).ok_or(PresetPlanError::AddressOverflow)?;
    let mut requests = Vec::new();
    if !config.use_force_multiple_coil {
        for (offset, value) in values.iter().enumerate() {
            let address = start_address.checked_add(u16::try_from(offset).map_err(|_| PresetPlanError::AddressOverflow)?)
                .ok_or(PresetPlanError::AddressOverflow)?;
            let data = if *value { vec![0xff, 0x00] } else { vec![0x00, 0x00] };
            requests.push(WriteRequest::new(unit_id, constants::FORCE_SINGLE_COIL, address, 1, data));
        }
        return Ok(requests);
    }

    for (chunk_index, chunk) in values.chunks(1968).enumerate() {
        let offset = chunk_index.checked_mul(1968).ok_or(PresetPlanError::AddressOverflow)?;
        let address = start_address.checked_add(u16::try_from(offset).map_err(|_| PresetPlanError::AddressOverflow)?)
            .ok_or(PresetPlanError::AddressOverflow)?;
        let mut packed = vec![0u8; (chunk.len() + 7) / 8];
        for (bit_index, value) in chunk.iter().enumerate() {
            if *value { packed[bit_index / 8] |= 1 << (bit_index % 8); }
        }
        requests.push(WriteRequest::new(
            unit_id, constants::FORCE_MULTIPLE_COILS, address,
            u16::try_from(chunk.len()).map_err(|_| PresetPlanError::AddressOverflow)?,
            packed,
        ));
    }
    Ok(requests)
}

pub fn build_register_preset_requests(
    unit_id: u8,
    start_address: u16,
    register_bytes: &[u8],
    config: &TcpClientNetworkConfig,
) -> Result<Vec<WriteRequest>, PresetPlanError> {
    if register_bytes.is_empty() { return Err(PresetPlanError::Empty); }
    if register_bytes.len() % 2 != 0 {
        return Err(PresetPlanError::RegisterDataNotWordAligned(register_bytes.len()));
    }
    let register_count = register_bytes.len() / 2;
    let chunk_size = if config.use_preset_multiple_register { 123 } else { 1 };
    let mut requests = Vec::new();
    for (chunk_index, chunk) in register_bytes.chunks(chunk_size * 2).enumerate() {
        let offset = chunk_index.checked_mul(chunk_size).ok_or(PresetPlanError::AddressOverflow)?;
        let address = start_address.checked_add(u16::try_from(offset).map_err(|_| PresetPlanError::AddressOverflow)?)
            .ok_or(PresetPlanError::AddressOverflow)?;
        let quantity = u16::try_from(chunk.len() / 2).map_err(|_| PresetPlanError::AddressOverflow)?;
        let function = if config.use_preset_multiple_register {
            constants::PRESET_MULTIPLE_REGISTER
        } else {
            constants::PRESET_SINGLE_REGISTER
        };
        requests.push(WriteRequest::new(unit_id, function, address, quantity, chunk.to_vec()));
    }
    let last_offset = u16::try_from(register_count - 1).map_err(|_| PresetPlanError::AddressOverflow)?;
    start_address.checked_add(last_offset).ok_or(PresetPlanError::AddressOverflow)?;
    Ok(requests)
}

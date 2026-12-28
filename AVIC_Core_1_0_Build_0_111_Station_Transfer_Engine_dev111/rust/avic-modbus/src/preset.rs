//! Niagara BModbusClientPresetCoils/PresetRegisters write planning.
//! Network flags select single-write vs multiple-write function codes.

use crate::profiles::TcpClientNetworkConfig;
use crate::config::ModbusClientConfig;
use crate::protocol::{constants, WriteRequest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetPlanError {
    Empty,
    RegisterDataNotWordAligned(usize),
    AddressOverflow,
    Numeric(crate::point_data::PointDataError),
    AddressNotWritable,
    AddressOutOfRange(i32),
}

/// Niagara BModbusClientPresetComponent address/status subscriber state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetAddressState {
    pub starting_address: crate::address::FlexAddress,
    pub absolute_starting_address: crate::address::FlexAddress,
    pub status_fault: bool,
    pub status_down: bool,
    pub status_disabled: bool,
}

impl PresetAddressState {
    pub fn new(starting_address: crate::address::FlexAddress) -> Self {
        Self {
            absolute_starting_address: starting_address.clone(),
            starting_address,
            status_fault: false,
            status_down: false,
            status_disabled: false,
        }
    }

    /// Called for both startingAddress changes and the device baseAddress
    /// subscriber event. Niagara validates the starting address first, then
    /// adds the device's normalized base address.
    pub fn update(
        &mut self,
        device_base_address: &crate::address::FlexAddress,
        device_down: bool,
        device_disabled: bool,
        address_valid: bool,
    ) {
        self.status_down = device_down;
        self.status_disabled = device_disabled;
        self.status_fault = !address_valid;
        if !address_valid { return; }

        let base = device_base_address.data_address().unwrap_or(0);
        let start = if self.starting_address.format() == crate::enums::AddressFormat::Modbus {
            self.starting_address.address().parse::<i32>().ok()
        } else {
            self.starting_address.data_address().ok()
        };
        let Some(start) = start else {
            self.absolute_starting_address = self.starting_address.clone();
            self.absolute_starting_address.set_address_from_int(base);
            return;
        };
        self.absolute_starting_address = self.starting_address.clone();
        self.absolute_starting_address.set_address_from_int(start.wrapping_add(base));
    }

    pub fn can_write(&self) -> bool {
        !self.status_fault && !self.status_down && !self.status_disabled
    }

    /// Resolve the Niagara subscriber's absolute address only when the
    /// preset component is healthy, enabled and configured with a valid address.
    pub fn checked_start_address(&self) -> Result<u16, PresetPlanError> {
        if !self.can_write() { return Err(PresetPlanError::AddressNotWritable); }
        let value = self.absolute_starting_address.data_address()
            .map_err(|_| PresetPlanError::AddressNotWritable)?;
        u16::try_from(value).map_err(|_| PresetPlanError::AddressOutOfRange(value))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetWriteMode {
    pub force_multiple_coils: bool,
    pub preset_multiple_registers: bool,
}

impl PresetWriteMode {
    pub fn resolve(device: ModbusClientConfig, network: &TcpClientNetworkConfig) -> Self {
        let (force_multiple_coils, preset_multiple_registers) = device.effective_write_flags(
            network.use_force_multiple_coil, network.use_preset_multiple_register,
        );
        Self { force_multiple_coils, preset_multiple_registers }
    }
}

pub fn build_coil_preset_requests_for_device(
    unit_id: u8, start_address: u16, values: &[bool],
    device: ModbusClientConfig, network: &TcpClientNetworkConfig,
) -> Result<Vec<WriteRequest>, PresetPlanError> {
    build_coil_preset_requests_with_mode(
        unit_id, start_address, values, PresetWriteMode::resolve(device, network).force_multiple_coils,
    )
}

/// Niagara ModbusWriteFloatRequest serializes a numeric value with the
/// configured data type and byte order, then uses the device's FC06/FC16 mode.
#[allow(clippy::too_many_arguments)]
pub fn build_float_preset_requests_for_device(
    unit_id: u8,
    start_address: u16,
    value: f64,
    data_type: crate::point_data::NiagaraDataType,
    float_3210_order: bool,
    long_3210_order: bool,
    device: ModbusClientConfig,
    network: &TcpClientNetworkConfig,
) -> Result<Vec<WriteRequest>, PresetPlanError> {
    let bytes = crate::point_data::encode_numeric(
        value, data_type, float_3210_order, long_3210_order,
    ).map_err(PresetPlanError::Numeric)?;
    build_register_preset_requests_for_device(
        unit_id, start_address, &bytes, device, network,
    )
}

pub fn build_register_preset_requests_for_device(
    unit_id: u8, start_address: u16, register_bytes: &[u8],
    device: ModbusClientConfig, network: &TcpClientNetworkConfig,
) -> Result<Vec<WriteRequest>, PresetPlanError> {
    build_register_preset_requests_with_mode(
        unit_id, start_address, register_bytes, PresetWriteMode::resolve(device, network).preset_multiple_registers,
    )
}

pub fn build_coil_preset_requests(
    unit_id: u8,
    start_address: u16,
    values: &[bool],
    config: &TcpClientNetworkConfig,
) -> Result<Vec<WriteRequest>, PresetPlanError> {
    build_coil_preset_requests_with_mode(unit_id, start_address, values, config.use_force_multiple_coil)
}

fn build_coil_preset_requests_with_mode(
    unit_id: u8, start_address: u16, values: &[bool], force_multiple: bool,
) -> Result<Vec<WriteRequest>, PresetPlanError> {
    if values.is_empty() { return Err(PresetPlanError::Empty); }
    let last_offset = u16::try_from(values.len() - 1).map_err(|_| PresetPlanError::AddressOverflow)?;
    start_address.checked_add(last_offset).ok_or(PresetPlanError::AddressOverflow)?;
    let mut requests = Vec::new();
    if !force_multiple {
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
        let mut packed = vec![0u8; chunk.len().div_ceil(8)];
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
    build_register_preset_requests_with_mode(unit_id, start_address, register_bytes, config.use_preset_multiple_register)
}

fn build_register_preset_requests_with_mode(
    unit_id: u8, start_address: u16, register_bytes: &[u8], preset_multiple: bool,
) -> Result<Vec<WriteRequest>, PresetPlanError> {
    if register_bytes.is_empty() { return Err(PresetPlanError::Empty); }
    if register_bytes.len() % 2 != 0 {
        return Err(PresetPlanError::RegisterDataNotWordAligned(register_bytes.len()));
    }
    let register_count = register_bytes.len() / 2;
    let chunk_size = if preset_multiple { 123 } else { 1 };
    let mut requests = Vec::new();
    for (chunk_index, chunk) in register_bytes.chunks(chunk_size * 2).enumerate() {
        let offset = chunk_index.checked_mul(chunk_size).ok_or(PresetPlanError::AddressOverflow)?;
        let address = start_address.checked_add(u16::try_from(offset).map_err(|_| PresetPlanError::AddressOverflow)?)
            .ok_or(PresetPlanError::AddressOverflow)?;
        let quantity = u16::try_from(chunk.len() / 2).map_err(|_| PresetPlanError::AddressOverflow)?;
        let function = if preset_multiple {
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

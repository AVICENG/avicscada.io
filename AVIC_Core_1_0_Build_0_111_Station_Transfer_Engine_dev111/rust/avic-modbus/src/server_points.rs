//! Niagara Modbus server point extensions: address/type validation, register
//! selection, value extraction and Station-facing point image semantics.
//! Ported from BModbusServerProxyExt and its Numeric/Boolean/RegisterBit subclasses.

use crate::enums::{DataByteOrder, RegisterKind};
use crate::point_data::{decode_boolean, decode_numeric, decode_register_bit, NiagaraDataType, NumericValue, PointDataError};
use crate::server::{ServerDeviceMemory, ServerMemoryError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerPointKind {
    Numeric { data_type: NiagaraDataType, register: RegisterKind },
    Boolean { register: RegisterKind },
    RegisterBit { register: RegisterKind, bit_number: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerPointBinding {
    /// Station-owned canonical point identity; never derived from an incoming
    /// Modbus request address.
    pub station_point_id: u64,
    pub data_address: u32,
    pub kind: ServerPointKind,
    pub byte_order: DataByteOrder,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerPointValue {
    Numeric(NumericValue),
    Boolean(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerPointError {
    Disabled,
    InvalidRegisterKind,
    InvalidAddress,
    Data(PointDataError),
    Memory(ServerMemoryError),
}
impl From<PointDataError> for ServerPointError { fn from(v: PointDataError) -> Self { Self::Data(v) } }
impl From<ServerMemoryError> for ServerPointError { fn from(v: ServerMemoryError) -> Self { Self::Memory(v) } }

impl ServerPointBinding {
    pub fn register_kind(&self) -> RegisterKind {
        match self.kind {
            ServerPointKind::Numeric { register, .. }
            | ServerPointKind::Boolean { register }
            | ServerPointKind::RegisterBit { register, .. } => register,
        }
    }

    pub fn register_quantity(&self) -> u16 {
        match self.kind {
            ServerPointKind::Numeric { data_type, .. } => data_type.register_count() as u16,
            _ => 1,
        }
    }

    /// Niagara's server numeric extension accepts analog address families only;
    /// a Boolean point uses coil/discrete status, and RegisterBit uses registers.
    pub fn validate(&self) -> Result<(), ServerPointError> {
        if !self.enabled { return Err(ServerPointError::Disabled); }
        let kind = self.register_kind();
        match self.kind {
            ServerPointKind::Numeric { .. } if kind.is_bit_access() => Err(ServerPointError::InvalidRegisterKind),
            ServerPointKind::Boolean { .. } if !kind.is_bit_access() => Err(ServerPointError::InvalidRegisterKind),
            ServerPointKind::RegisterBit { .. } if kind.is_bit_access() => Err(ServerPointError::InvalidRegisterKind),
            ServerPointKind::RegisterBit { bit_number, .. } if bit_number > 15 => Err(ServerPointError::Data(PointDataError::InvalidBitNumber(bit_number))),
            _ => Ok(()),
        }
    }

    /// Read the published Station point value from the server memory image.
    /// Holding/input selection and word order follow Niagara proxy properties.
    pub fn read(&self, memory: &ServerDeviceMemory) -> Result<ServerPointValue, ServerPointError> {
        self.validate()?;
        let bytes = match self.register_kind() {
            RegisterKind::HoldingRegister => memory.read_holding_registers(self.data_address, self.register_quantity())?,
            RegisterKind::InputRegister => memory.read_input_registers(self.data_address, self.register_quantity())?,
            RegisterKind::DiscreteCoil => memory.read_coils(self.data_address, 1)?,
            RegisterKind::DiscreteInput => memory.read_discrete_inputs(self.data_address, 1)?,
        };
        match self.kind {
            ServerPointKind::Numeric { data_type, .. } => {
                let reverse = self.byte_order == DataByteOrder::Order3210;
                Ok(ServerPointValue::Numeric(decode_numeric(&bytes, data_type, reverse, reverse)?))
            }
            ServerPointKind::Boolean { .. } =>
                Ok(ServerPointValue::Boolean(decode_boolean(&bytes, 0)?)),
            // Niagara BModbusServerRegisterBitProxyExt assembles the
            // register as high-byte << 8 | low-byte and applies bitNumber
            // directly; it does not apply the proxy byte-order setting.
            ServerPointKind::RegisterBit { bit_number, .. } =>
                Ok(ServerPointValue::Boolean(decode_register_bit(&bytes, bit_number, false)?))
        }
    }

    /// Station update path. Input registers and discrete inputs are writable
    /// internally by Station but remain read-only to Modbus client requests.
    pub fn station_write_boolean(&self, memory: &mut ServerDeviceMemory, value: bool) -> Result<(), ServerPointError> {
        self.validate()?;
        match self.kind {
            ServerPointKind::Boolean { register: RegisterKind::DiscreteCoil } =>
                memory.write_single_coil(self.data_address, value)?,
            ServerPointKind::Boolean { register: RegisterKind::DiscreteInput } =>
                memory.write_discrete_input(self.data_address, value)?,
            _ => return Err(ServerPointError::InvalidRegisterKind),
        }
        Ok(())
    }

    pub fn encode_station_value(&self, value: &ServerPointValue) -> Result<Vec<u8>, ServerPointError> {
        self.validate()?;
        match (self.kind, value) {
            (ServerPointKind::Numeric { data_type, .. }, ServerPointValue::Numeric(number)) =>
                Ok(crate::point_data::encode_numeric(*number, data_type, self.byte_order)?),
            (ServerPointKind::Boolean { .. } | ServerPointKind::RegisterBit { .. }, ServerPointValue::Boolean(bit)) =>
                Ok(vec![u8::from(*bit)]),
            _ => Err(ServerPointError::InvalidRegisterKind),
        }
    }

    pub fn station_write_value(
        &self, memory: &mut ServerDeviceMemory, value: &ServerPointValue,
    ) -> Result<Vec<u8>, ServerPointError> {
        let encoded = self.encode_station_value(value)?;
        match self.kind {
            ServerPointKind::Numeric { .. } => self.station_write_numeric_bytes(memory, &encoded)?,
            ServerPointKind::Boolean { .. } => self.station_write_boolean(memory, value == &ServerPointValue::Boolean(true))?,
            ServerPointKind::RegisterBit { register, bit_number } => {
                let current = match register {
                    RegisterKind::HoldingRegister => memory.read_holding_registers(self.data_address, 1)?,
                    RegisterKind::InputRegister => memory.read_input_registers(self.data_address, 1)?,
                    _ => return Err(ServerPointError::InvalidRegisterKind),
                };
                if current.len() != 2 { return Err(ServerPointError::InvalidAddress); }
                let mut word = u16::from_be_bytes([current[0], current[1]]);
                let mask = 1u16 << bit_number;
                if value == &ServerPointValue::Boolean(true) { word |= mask; } else { word &= !mask; }
                match register {
                    RegisterKind::HoldingRegister => memory.write_holding_registers(self.data_address, &word.to_be_bytes())?,
                    RegisterKind::InputRegister => memory.write_input_registers(self.data_address, &word.to_be_bytes())?,
                    _ => return Err(ServerPointError::InvalidRegisterKind),
                }
            }
        }
        Ok(encoded)
    }

    pub fn station_write_numeric_bytes(&self, memory: &mut ServerDeviceMemory, bytes: &[u8]) -> Result<(), ServerPointError> {
        self.validate()?;
        match self.register_kind() {
            RegisterKind::HoldingRegister => memory.write_holding_registers(self.data_address, bytes)?,
            RegisterKind::InputRegister => memory.write_input_registers(self.data_address, bytes)?,
            _ => return Err(ServerPointError::InvalidRegisterKind),
        }
        Ok(())
    }
}

/// Build an index of server point bindings by their Station-owned identity.
/// Duplicate point IDs are rejected rather than silently shadowed.
pub fn index_server_points(points: &[ServerPointBinding]) -> Result<std::collections::BTreeMap<u64, ServerPointBinding>, u64> {
    let mut index = std::collections::BTreeMap::new();
    for point in points {
        if index.insert(point.station_point_id, *point).is_some() {
            return Err(point.station_point_id);
        }
    }
    Ok(index)
}

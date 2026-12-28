//! Niagara modbusCore-wb BModbusPointManager behavior, expressed as Station-owned Rust contracts.
//!
//! This module is the protocol-side engineering model behind the HTML5 Point
//! Manager. It validates a complete create operation before the Station tree
//! is mutated; it does not create synthetic point IDs or write directly to a
//! transport session.

use crate::address::FlexAddress;
use crate::enums::{AddressFormat, DataType, RegisterKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointManagerKind {
    Client,
    Server,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedPointKind {
    Boolean,
    Numeric,
    EnumBits,
    NumericBits,
    RegisterBit,
    String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointCreateRequest {
    pub station_point_id: u64,
    pub proxy_id: u64,
    pub kind: ManagedPointKind,
    pub address: FlexAddress,
    pub register_kind: RegisterKind,
    pub data_type: DataType,
    pub bit_offset: Option<u8>,
    pub number_registers: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointCreatePlan {
    pub manager: PointManagerKind,
    pub station_point_id: u64,
    pub proxy_id: u64,
    pub kind: ManagedPointKind,
    pub address: FlexAddress,
    pub register_kind: RegisterKind,
    pub function_code: u8,
    pub data_type: DataType,
    pub register_span: u16,
    pub bit_offset: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointManagerError {
    ZeroStationPointId,
    ZeroProxyId,
    DuplicateStationPointId(u64),
    DuplicateProxyId(u64),
    InvalidAddress,
    AddressRegisterMismatch,
    PointRegisterMismatch(ManagedPointKind),
    BitOffsetRequired,
    BitOffsetOutOfRange(u8),
    UnexpectedBitOffset,
    StringRegisterCountRequired,
    StringRegisterCountOutOfRange(u16),
    UnexpectedStringRegisterCount,
    NumericTypeNotSupported(DataType),
}

impl PointCreateRequest {
    pub fn plan(&self, manager: PointManagerKind) -> Result<PointCreatePlan, PointManagerError> {
        if self.station_point_id == 0 {
            return Err(PointManagerError::ZeroStationPointId);
        }
        if self.proxy_id == 0 {
            return Err(PointManagerError::ZeroProxyId);
        }
        if !self.address.is_valid() {
            return Err(PointManagerError::InvalidAddress);
        }

        if self.address.format() == AddressFormat::Modbus {
            let address_kind = if self.address.is_modbus_holding_address() {
                Some(RegisterKind::HoldingRegister)
            } else if self.address.is_modbus_input_address() {
                Some(RegisterKind::InputRegister)
            } else if self.address.is_modbus_coil_address() {
                Some(RegisterKind::DiscreteCoil)
            } else if self.address.is_modbus_status_address() {
                Some(RegisterKind::DiscreteInput)
            } else {
                None
            };
            if address_kind != Some(self.register_kind) {
                return Err(PointManagerError::AddressRegisterMismatch);
            }
        }

        let register_span = match self.kind {
            ManagedPointKind::Boolean | ManagedPointKind::EnumBits => {
                if !self.register_kind.is_bit_access() {
                    return Err(PointManagerError::PointRegisterMismatch(self.kind));
                }
                if self.bit_offset.is_some() || self.number_registers.is_some() {
                    return Err(if self.bit_offset.is_some() {
                        PointManagerError::UnexpectedBitOffset
                    } else {
                        PointManagerError::UnexpectedStringRegisterCount
                    });
                }
                1
            }
            ManagedPointKind::Numeric | ManagedPointKind::NumericBits => {
                if self.register_kind.is_bit_access() {
                    return Err(PointManagerError::PointRegisterMismatch(self.kind));
                }
                if self.bit_offset.is_some() || self.number_registers.is_some() {
                    return Err(if self.bit_offset.is_some() {
                        PointManagerError::UnexpectedBitOffset
                    } else {
                        PointManagerError::UnexpectedStringRegisterCount
                    });
                }
                match self.data_type {
                    DataType::Long | DataType::Float => 2,
                    DataType::Integer | DataType::SignedInteger | DataType::UnsignedLong => 1,
                }
            }
            ManagedPointKind::RegisterBit => {
                if self.register_kind.is_bit_access() {
                    return Err(PointManagerError::PointRegisterMismatch(self.kind));
                }
                let offset = self.bit_offset.ok_or(PointManagerError::BitOffsetRequired)?;
                if offset > 15 {
                    return Err(PointManagerError::BitOffsetOutOfRange(offset));
                }
                if self.number_registers.is_some() {
                    return Err(PointManagerError::UnexpectedStringRegisterCount);
                }
                1
            }
            ManagedPointKind::String => {
                if self.register_kind.is_bit_access() {
                    return Err(PointManagerError::PointRegisterMismatch(self.kind));
                }
                if self.bit_offset.is_some() {
                    return Err(PointManagerError::UnexpectedBitOffset);
                }
                let count = self.number_registers.ok_or(PointManagerError::StringRegisterCountRequired)?;
                if !(1..=125).contains(&count) {
                    return Err(PointManagerError::StringRegisterCountOutOfRange(count));
                }
                count
            }
        };

        if manager == PointManagerKind::Server && self.register_kind.is_bit_access()
            && matches!(self.kind, ManagedPointKind::Numeric | ManagedPointKind::NumericBits | ManagedPointKind::RegisterBit | ManagedPointKind::String)
        {
            return Err(PointManagerError::PointRegisterMismatch(self.kind));
        }

        Ok(PointCreatePlan {
            manager,
            station_point_id: self.station_point_id,
            proxy_id: self.proxy_id,
            kind: self.kind,
            address: self.address.clone(),
            register_kind: self.register_kind,
            function_code: self.register_kind.function_code(),
            data_type: self.data_type,
            register_span,
            bit_offset: self.bit_offset,
        })
    }
}

/// Validate the complete Manager selection before the caller commits any tree
/// mutation. Niagara's Manager creates rows as a batch; partial creation on a
/// late validation error is deliberately prevented at the Station boundary.
pub fn plan_point_creation_batch(
    manager: PointManagerKind,
    requests: &[PointCreateRequest],
) -> Result<Vec<PointCreatePlan>, PointManagerError> {
    let mut point_ids = std::collections::BTreeSet::new();
    let mut proxy_ids = std::collections::BTreeSet::new();
    let mut plans = Vec::with_capacity(requests.len());
    for request in requests {
        if !point_ids.insert(request.station_point_id) {
            return Err(PointManagerError::DuplicateStationPointId(request.station_point_id));
        }
        if !proxy_ids.insert(request.proxy_id) {
            return Err(PointManagerError::DuplicateProxyId(request.proxy_id));
        }
        plans.push(request.plan(manager)?);
    }
    Ok(plans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enums::AddressFormat;

    fn request(kind: ManagedPointKind, address: &str, register_kind: RegisterKind) -> PointCreateRequest {
        PointCreateRequest {
            station_point_id: 1,
            proxy_id: 11,
            kind,
            address: FlexAddress::new(AddressFormat::Modbus, address),
            register_kind,
            data_type: DataType::Integer,
            bit_offset: None,
            number_registers: None,
        }
    }

    #[test]
    fn point_manager_builds_typed_numeric_and_string_spans() {
        let mut numeric = request(ManagedPointKind::Numeric, "40001", RegisterKind::HoldingRegister);
        numeric.data_type = DataType::Float;
        assert_eq!(numeric.plan(PointManagerKind::Client).unwrap().register_span, 2);

        let mut string = request(ManagedPointKind::String, "40010", RegisterKind::HoldingRegister);
        string.number_registers = Some(12);
        assert_eq!(string.plan(PointManagerKind::Client).unwrap().register_span, 12);
    }

    #[test]
    fn point_manager_rejects_register_family_mismatch_and_bad_bit_offset() {
        let bad = request(ManagedPointKind::Numeric, "00001", RegisterKind::HoldingRegister);
        assert_eq!(bad.plan(PointManagerKind::Client), Err(PointManagerError::AddressRegisterMismatch));

        let mut bit = request(ManagedPointKind::RegisterBit, "40001", RegisterKind::HoldingRegister);
        bit.bit_offset = Some(16);
        assert_eq!(bit.plan(PointManagerKind::Client), Err(PointManagerError::BitOffsetOutOfRange(16)));
    }

    #[test]
    fn point_manager_batch_is_atomic_and_rejects_duplicate_station_ids() {
        let first = request(ManagedPointKind::Boolean, "00001", RegisterKind::DiscreteCoil);
        let mut second = first.clone();
        second.proxy_id = 12;
        assert_eq!(
            plan_point_creation_batch(PointManagerKind::Client, &[first, second]),
            Err(PointManagerError::DuplicateStationPointId(1))
        );
    }
}

//! Native point-manager semantics recovered from Niagara BACnet and Modbus JARs.
//!
//! Java classes are behavioral evidence only. This module defines AVIC-owned
//! identities and validation rules; it does not embed or execute Java code.
//!
//! Evidence inspected:
//! - bacnet-wb.jar: BBacnetPointManager, PointLearn, BacnetPointController
//! - modbusCore-wb.jar: BModbusPointManager$ModbusPointController
//! - modbusCore-rt.jar: BFlexAddress, BAddressFormatEnum

use serde::{Deserialize, Serialize};

pub const MAX_BACNET_OBJECT_INSTANCE: u32 = 4_194_303;

/// Niagara's PointLearn.isExisting compares the complete BACnet source key:
/// Object Identifier + property identifier tag + array index. A missing
/// textual index is represented internally by -1 in Niagara; AVIC uses None.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointSourceKey {
    pub object_type: u16,
    pub object_instance: u32,
    pub property_identifier: String,
    pub array_index: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetPointKeyError {
    ObjectTypeOutOfRange,
    ObjectInstanceOutOfRange,
    EmptyPropertyIdentifier,
    PropertyIdentifierTooLong,
    ArrayIndexOutOfRange,
}

impl BacnetPointSourceKey {
    pub fn validate(&self) -> Result<(), BacnetPointKeyError> {
        // BBacnetObjectIdentifier uses a 10-bit object type and 22-bit instance.
        if self.object_type > 1_023 {
            return Err(BacnetPointKeyError::ObjectTypeOutOfRange);
        }
        if self.object_instance > MAX_BACNET_OBJECT_INSTANCE {
            return Err(BacnetPointKeyError::ObjectInstanceOutOfRange);
        }
        if self.property_identifier.trim().is_empty() {
            return Err(BacnetPointKeyError::EmptyPropertyIdentifier);
        }
        if self.property_identifier.len() > 128 {
            return Err(BacnetPointKeyError::PropertyIdentifierTooLong);
        }
        if self.array_index.is_some_and(|index| index > i32::MAX as u32) {
            return Err(BacnetPointKeyError::ArrayIndexOutOfRange);
        }
        Ok(())
    }
}

/// Niagara BFlexAddress address-format enum. Hex/decimal addresses are not
/// interpreted as 0x/1x/3x/4x register notation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModbusAddressFormat {
    Hex,
    Decimal,
    Modbus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModbusAddressSpace {
    Coil,
    Status,
    InputRegister,
    HoldingRegister,
    /// Hex/decimal format carries a raw address without 0x/1x/3x/4x class.
    Raw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModbusFlexAddress {
    pub format: ModbusAddressFormat,
    pub value: u16,
    pub space: ModbusAddressSpace,
    /// Niagara getDataAddress() normalization, not the displayed address.
    pub protocol_offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModbusAddressError {
    Empty,
    InvalidDigits,
    OutOfRange,
    ReservedModbusRange,
    InvalidPointTypeForAddress,
}

impl ModbusFlexAddress {
    /// Parse the same address classes used by BFlexAddress.setAddressFromString.
    /// Modbus notation is 1-based; the normalized protocol offset is 0-based.
    pub fn parse(format: ModbusAddressFormat, input: &str) -> Result<Self, ModbusAddressError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(ModbusAddressError::Empty);
        }
        let radix = match format {
            ModbusAddressFormat::Hex => 16,
            ModbusAddressFormat::Decimal | ModbusAddressFormat::Modbus => 10,
        };
        let value = u32::from_str_radix(input, radix)
            .map_err(|_| ModbusAddressError::InvalidDigits)?;

        match format {
            ModbusAddressFormat::Hex if value > 0xFFFF => {
                return Err(ModbusAddressError::OutOfRange);
            }
            ModbusAddressFormat::Decimal if value > 65_535 => {
                return Err(ModbusAddressError::OutOfRange);
            }
            ModbusAddressFormat::Modbus => {
                if value > 65_535 {
                    return Err(ModbusAddressError::OutOfRange);
                }
                // Niagara rejects 10000, 20000..=29999, 30000, 40000,
                // and all values >= 50000 in Modbus notation.
                if value == 10_000
                    || (20_000..=30_000).contains(&value)
                    || value == 40_000
                    || value >= 50_000
                {
                    return Err(ModbusAddressError::ReservedModbusRange);
                }
            }
            _ => {}
        }

        let (space, protocol_offset) = match format {
            ModbusAddressFormat::Modbus if value > 40_000 => {
                (ModbusAddressSpace::HoldingRegister, value as i32 - 40_001)
            }
            ModbusAddressFormat::Modbus if value > 30_000 => {
                (ModbusAddressSpace::InputRegister, value as i32 - 30_001)
            }
            ModbusAddressFormat::Modbus if value > 10_000 => {
                (ModbusAddressSpace::Status, value as i32 - 10_001)
            }
            ModbusAddressFormat::Modbus => (ModbusAddressSpace::Coil, value as i32 - 1),
            _ => (ModbusAddressSpace::Raw, value as i32),
        };

        Ok(Self {
            format,
            value: value as u16,
            space,
            protocol_offset,
        })
    }

    pub fn validate_for_point(
        &self,
        point_kind: ModbusPointKind,
        slave_manager: bool,
    ) -> Result<(), ModbusAddressError> {
        if self.format != ModbusAddressFormat::Modbus {
            return Ok(());
        }
        let valid = match point_kind {
            // Niagara read numeric/register-bit/numeric-bit/enum-bit point types.
            ModbusPointKind::NumericRead
            | ModbusPointKind::RegisterBitRead
            | ModbusPointKind::NumericBitsRead
            | ModbusPointKind::EnumBitsRead => matches!(
                self.space,
                ModbusAddressSpace::InputRegister | ModbusAddressSpace::HoldingRegister
            ),
            // Niagara writable numeric/register-bit/numeric-bit/enum-bit types.
            ModbusPointKind::NumericWrite
            | ModbusPointKind::RegisterBitWrite
            | ModbusPointKind::NumericBitsWrite
            | ModbusPointKind::EnumBitsWrite => {
                if slave_manager {
                    matches!(
                        self.space,
                        ModbusAddressSpace::InputRegister | ModbusAddressSpace::HoldingRegister
                    )
                } else {
                    self.space == ModbusAddressSpace::HoldingRegister
                }
            }
            ModbusPointKind::BooleanRead => matches!(
                self.space,
                ModbusAddressSpace::Coil | ModbusAddressSpace::Status
            ),
            ModbusPointKind::BooleanWrite => {
                if slave_manager {
                    matches!(
                        self.space,
                        ModbusAddressSpace::Coil | ModbusAddressSpace::Status
                    )
                } else {
                    self.space == ModbusAddressSpace::Coil
                }
            }
            // Niagara's validAddress leaves other component types unrestricted.
            ModbusPointKind::Other => true,
        };
        if valid {
            Ok(())
        } else {
            Err(ModbusAddressError::InvalidPointTypeForAddress)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModbusPointKind {
    NumericRead,
    NumericWrite,
    BooleanRead,
    BooleanWrite,
    RegisterBitRead,
    RegisterBitWrite,
    NumericBitsRead,
    NumericBitsWrite,
    EnumBitsRead,
    EnumBitsWrite,
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bacnet_source_identity_includes_property_and_array_index() {
        let base = BacnetPointSourceKey {
            object_type: 0,
            object_instance: 42,
            property_identifier: "presentValue".into(),
            array_index: None,
        };
        let mut array_item = base.clone();
        array_item.array_index = Some(1);
        let mut another_property = base.clone();
        another_property.property_identifier = "relinquishDefault".into();

        assert!(base.validate().is_ok());
        assert_ne!(base, array_item);
        assert_ne!(base, another_property);
    }

    #[test]
    fn bacnet_object_identifier_bounds_match_10_bit_type_and_22_bit_instance() {
        let valid = BacnetPointSourceKey {
            object_type: 1_023,
            object_instance: MAX_BACNET_OBJECT_INSTANCE,
            property_identifier: "objectName".into(),
            array_index: None,
        };
        assert!(valid.validate().is_ok());
        let invalid = BacnetPointSourceKey {
            object_type: 1_024,
            ..valid
        };
        assert_eq!(
            invalid.validate(),
            Err(BacnetPointKeyError::ObjectTypeOutOfRange)
        );
    }

    #[test]
    fn modbus_notation_maps_1_based_addresses_to_zero_based_offsets() {
        let coil = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "00001").unwrap();
        let status = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "10001").unwrap();
        let input = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "30001").unwrap();
        let holding = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "40001").unwrap();

        assert_eq!(coil.space, ModbusAddressSpace::Coil);
        assert_eq!(status.space, ModbusAddressSpace::Status);
        assert_eq!(input.space, ModbusAddressSpace::InputRegister);
        assert_eq!(holding.space, ModbusAddressSpace::HoldingRegister);
        assert_eq!(
            [coil.protocol_offset, status.protocol_offset, input.protocol_offset, holding.protocol_offset],
            [0, 0, 0, 0]
        );
        let zero = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "0").unwrap();
        assert_eq!(zero.protocol_offset, -1);
    }

    #[test]
    fn modbus_reserved_address_bands_are_rejected() {
        for address in ["10000", "20000", "25000", "30000", "40000", "50000"] {
            assert_eq!(
                ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, address),
                Err(ModbusAddressError::ReservedModbusRange),
                "address {address}"
            );
        }
    }

    #[test]
    fn modbus_point_types_follow_niagara_read_write_address_rules() {
        let input = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "30001").unwrap();
        let holding = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "40001").unwrap();
        let coil = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "00001").unwrap();

        assert!(input.validate_for_point(ModbusPointKind::NumericRead, false).is_ok());
        assert!(input.validate_for_point(ModbusPointKind::NumericWrite, false).is_err());
        assert!(input.validate_for_point(ModbusPointKind::NumericWrite, true).is_ok());
        assert!(holding.validate_for_point(ModbusPointKind::NumericWrite, false).is_ok());
        assert!(coil.validate_for_point(ModbusPointKind::BooleanRead, false).is_ok());
        assert!(coil.validate_for_point(ModbusPointKind::BooleanWrite, false).is_ok());
        assert!(holding.validate_for_point(ModbusPointKind::BooleanWrite, false).is_err());
    }

    #[test]
    fn non_modbus_address_formats_remain_raw_addresses() {
        let hex = ModbusFlexAddress::parse(ModbusAddressFormat::Hex, "00FF").unwrap();
        let decimal = ModbusFlexAddress::parse(ModbusAddressFormat::Decimal, "255").unwrap();
        assert_eq!(hex.protocol_offset, 255);
        assert_eq!(decimal.protocol_offset, 255);
        assert_eq!(hex.space, ModbusAddressSpace::Raw);
        assert_eq!(decimal.space, ModbusAddressSpace::Raw);
    }
}

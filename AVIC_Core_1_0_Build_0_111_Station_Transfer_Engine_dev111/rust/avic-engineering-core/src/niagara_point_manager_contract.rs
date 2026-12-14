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
        if self
            .array_index
            .is_some_and(|index| index > i32::MAX as u32)
        {
            return Err(BacnetPointKeyError::ArrayIndexOutOfRange);
        }
        Ok(())
    }
}

/// Exact Niagara BACnet Learn type choices derived from PointLearn.toTypes().
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetLearnPointType {
    NumericPoint,
    NumericWritable,
    BooleanPoint,
    BooleanWritable,
    EnumPoint,
    EnumWritable,
    StringPoint,
    StringWritable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetLearnAsnType {
    Null,
    Boolean,
    UnsignedOrSigned,
    RealOrDouble,
    OctetOrBitString,
    CharacterString,
    Enumerated,
    DateTimeOrOther,
    NoLearnTypes,
    Array,
    Unsupported,
}

impl BacnetLearnAsnType {
    /// Maps the numeric ASN tags used by PointLearn.toTypes() switch.
    pub fn from_niagara_tag(tag: i32) -> Self {
        match tag {
            0 => Self::Null,
            1 => Self::Boolean,
            2 | 3 => Self::UnsignedOrSigned,
            4 | 5 => Self::RealOrDouble,
            6 | 8 => Self::OctetOrBitString,
            7 => Self::CharacterString,
            9 => Self::Enumerated,
            10..=12 => Self::DateTimeOrOther,
            -2 => Self::Array,
            -1 | -3 => Self::NoLearnTypes,
            _ => Self::Unsupported,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetLearnEvidence {
    pub object_type: u16,
    /// BACnet ASN.1 tag category resolved from Device.getPropertyInfo(),
    /// or inferred from the discovered value type when metadata is absent.
    pub asn_type: BacnetLearnAsnType,
    pub property_is_binary_pv: bool,
    /// BACnet array index: Niagara rejects array-element Learn when <= 0.
    pub array_index: Option<i32>,
}

fn append_numeric_types(out: &mut Vec<BacnetLearnPointType>, writable: bool) {
    if writable {
        out.push(BacnetLearnPointType::NumericWritable);
        out.push(BacnetLearnPointType::NumericPoint);
    } else {
        out.push(BacnetLearnPointType::NumericPoint);
        out.push(BacnetLearnPointType::NumericWritable);
    }
}

fn append_boolean_types(out: &mut Vec<BacnetLearnPointType>, writable: bool) {
    if writable {
        out.push(BacnetLearnPointType::BooleanWritable);
        out.push(BacnetLearnPointType::BooleanPoint);
    } else {
        out.push(BacnetLearnPointType::BooleanPoint);
        out.push(BacnetLearnPointType::BooleanWritable);
    }
}

fn append_enum_types(out: &mut Vec<BacnetLearnPointType>, writable: bool) {
    if writable {
        out.push(BacnetLearnPointType::EnumWritable);
        out.push(BacnetLearnPointType::EnumPoint);
    } else {
        out.push(BacnetLearnPointType::EnumPoint);
        out.push(BacnetLearnPointType::EnumWritable);
    }
}

/// Implements PointLearn.toTypes() choice logic. Ordering matches Niagara's
/// addNumericTypes/addBooleanTypes/addEnumTypes and trailing string choices.
pub fn bacnet_learn_point_types(e: BacnetLearnEvidence) -> Option<Vec<BacnetLearnPointType>> {
    let writable_object = matches!(e.object_type, 1 | 4 | 14);
    let mut out = Vec::new();
    if e.asn_type == BacnetLearnAsnType::Array {
        if !e.array_index.is_some_and(|index| index > 0) {
            return None;
        }
        match e.object_type {
            1 | 2 => {
                append_numeric_types(&mut out, true);
                append_boolean_types(&mut out, true);
                append_enum_types(&mut out, true);
            }
            4 | 5 => {
                append_boolean_types(&mut out, true);
                append_enum_types(&mut out, true);
                append_numeric_types(&mut out, true);
            }
            14 | 19 => {
                append_enum_types(&mut out, true);
                append_numeric_types(&mut out, true);
                append_boolean_types(&mut out, true);
            }
            _ => {
                append_numeric_types(&mut out, false);
                append_boolean_types(&mut out, false);
                append_enum_types(&mut out, false);
            }
        }
    } else {
        match e.asn_type {
            BacnetLearnAsnType::Null | BacnetLearnAsnType::NoLearnTypes => return None,
            BacnetLearnAsnType::Boolean => append_boolean_types(&mut out, writable_object),
            BacnetLearnAsnType::UnsignedOrSigned => {
                append_enum_types(&mut out, writable_object);
                append_boolean_types(&mut out, writable_object);
            }
            BacnetLearnAsnType::RealOrDouble => append_numeric_types(&mut out, writable_object),
            BacnetLearnAsnType::Enumerated => {
                if e.property_is_binary_pv {
                    append_boolean_types(&mut out, writable_object);
                }
                append_enum_types(&mut out, writable_object);
            }
            BacnetLearnAsnType::OctetOrBitString
            | BacnetLearnAsnType::CharacterString
            | BacnetLearnAsnType::DateTimeOrOther
            | BacnetLearnAsnType::Unsupported
            | BacnetLearnAsnType::Array => {}
        }
    }
    out.push(BacnetLearnPointType::StringPoint);
    out.push(BacnetLearnPointType::StringWritable);
    Some(out)
}

/// Exact Modbus point types offered by Niagara ModbusPointModel.getNewTypes().
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModbusManagerPointType {
    BooleanWritable,
    BooleanPoint,
    NumericWritable,
    NumericPoint,
    RegisterBitWritable,
    RegisterBitPoint,
    StringPoint,
    StringWritable,
    EnumBitsWritable,
    EnumBitsPoint,
    NumericBitsWritable,
    NumericBitsPoint,
}

pub fn modbus_point_manager_new_types(slave_manager: bool) -> Vec<ModbusManagerPointType> {
    let mut types = vec![
        ModbusManagerPointType::BooleanWritable,
        ModbusManagerPointType::BooleanPoint,
        ModbusManagerPointType::NumericWritable,
        ModbusManagerPointType::NumericPoint,
        ModbusManagerPointType::RegisterBitWritable,
        ModbusManagerPointType::RegisterBitPoint,
    ];
    if !slave_manager {
        types.extend([
            ModbusManagerPointType::StringPoint,
            ModbusManagerPointType::StringWritable,
            ModbusManagerPointType::EnumBitsWritable,
            ModbusManagerPointType::EnumBitsPoint,
            ModbusManagerPointType::NumericBitsWritable,
            ModbusManagerPointType::NumericBitsPoint,
        ]);
    }
    types
}

/// Frozen enum values recovered from modbusCore-rt.jar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ModbusRegisterType {
    Holding = 0,
    Input = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ModbusDataType {
    IntegerType = 0,
    LongType = 1,
    FloatType = 2,
    SignedInteger = 3,
    UnsignedLong = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ModbusStatusType {
    Coil = 0,
    Input = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
/// Niagara BFlexAddress address-format enum. Hex/decimal addresses are not
/// interpreted as 0x/1x/3x/4x register notation.
pub enum ModbusAddressFormat {
    Hex = 0,
    Decimal = 1,
    Modbus = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModbusAddressSpace {
    /// Niagara considers 0..9999 coil/digital.
    Coil,
    /// Niagara considers 10001..19999 status/digital.
    Status,
    InputRegister,
    HoldingRegister,
    /// 10000 and 20000..29999 are valid digital addresses, but are not
    /// classified by Niagara as coil or status.
    DigitalOther,
    /// 30000 and 40000 are valid analog addresses but are not classified as
    /// input or holding registers by Niagara's predicates.
    AnalogOther,
    /// Hex/decimal format carries a raw address without Modbus class.
    Raw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModbusFlexAddress {
    pub format: ModbusAddressFormat,
    pub value: i32,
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
        if input.is_empty() {
            return Err(ModbusAddressError::Empty);
        }
        let radix = match format {
            ModbusAddressFormat::Hex => 16,
            ModbusAddressFormat::Decimal | ModbusAddressFormat::Modbus => 10,
        };
        let value =
            u32::from_str_radix(input, radix).map_err(|_| ModbusAddressError::InvalidDigits)?;
        if value > i32::MAX as u32 {
            return Err(ModbusAddressError::OutOfRange);
        }

        match format {
            // Niagara BFlexAddress parses with java.lang.Integer, not u16.
            // Hex and Decimal formats accept any non-negative signed 32-bit value.
            ModbusAddressFormat::Modbus if value >= 50_000 => {
                return Err(ModbusAddressError::ReservedModbusRange);
            }
            _ => {}
        }

        let (space, protocol_offset) = match format {
            ModbusAddressFormat::Modbus if value > 40_000 => {
                (ModbusAddressSpace::HoldingRegister, value as i32 - 40_001)
            }
            ModbusAddressFormat::Modbus if value > 30_000 && value < 40_000 => {
                (ModbusAddressSpace::InputRegister, value as i32 - 30_001)
            }
            ModbusAddressFormat::Modbus if value == 40_000 => {
                (ModbusAddressSpace::AnalogOther, value as i32 - 30_001)
            }
            ModbusAddressFormat::Modbus if value == 30_000 => {
                (ModbusAddressSpace::AnalogOther, value as i32 - 20_001)
            }
            ModbusAddressFormat::Modbus if value > 20_000 => {
                (ModbusAddressSpace::DigitalOther, value as i32 - 20_001)
            }
            ModbusAddressFormat::Modbus if value == 20_000 => {
                (ModbusAddressSpace::DigitalOther, value as i32 - 10_001)
            }
            ModbusAddressFormat::Modbus if value > 10_000 => {
                (ModbusAddressSpace::Status, value as i32 - 10_001)
            }
            ModbusAddressFormat::Modbus if value >= 10_000 => {
                (ModbusAddressSpace::DigitalOther, value as i32 - 1)
            }
            ModbusAddressFormat::Modbus => (ModbusAddressSpace::Coil, value as i32 - 1),
            _ => (ModbusAddressSpace::Raw, value as i32),
        };

        Ok(Self {
            format,
            value: value as i32,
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
        let value = self.value as u32;
        let analog_address = (30_000..50_000).contains(&value);
        let digital_address = value < 30_000;
        let holding_address = (40_001..50_000).contains(&value);
        let coil_address = value < 10_000;
        let valid = match point_kind {
            // Niagara read numeric/register-bit/numeric-bit/enum-bit point types.
            ModbusPointKind::NumericRead
            | ModbusPointKind::RegisterBitRead
            | ModbusPointKind::NumericBitsRead
            | ModbusPointKind::EnumBitsRead => analog_address,
            // Niagara writable numeric/register-bit/numeric-bit/enum-bit types.
            ModbusPointKind::NumericWrite
            | ModbusPointKind::RegisterBitWrite
            | ModbusPointKind::NumericBitsWrite
            | ModbusPointKind::EnumBitsWrite => {
                if slave_manager {
                    analog_address
                } else {
                    holding_address
                }
            }
            ModbusPointKind::BooleanRead => digital_address,
            ModbusPointKind::BooleanWrite => {
                if slave_manager {
                    digital_address
                } else {
                    coil_address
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
    fn bacnet_asn_tags_match_pointlearn_switch_cases() {
        assert_eq!(
            BacnetLearnAsnType::from_niagara_tag(0),
            BacnetLearnAsnType::Null
        );
        assert_eq!(
            BacnetLearnAsnType::from_niagara_tag(1),
            BacnetLearnAsnType::Boolean
        );
        assert_eq!(
            BacnetLearnAsnType::from_niagara_tag(2),
            BacnetLearnAsnType::UnsignedOrSigned
        );
        assert_eq!(
            BacnetLearnAsnType::from_niagara_tag(4),
            BacnetLearnAsnType::RealOrDouble
        );
        assert_eq!(
            BacnetLearnAsnType::from_niagara_tag(9),
            BacnetLearnAsnType::Enumerated
        );
        assert_eq!(
            BacnetLearnAsnType::from_niagara_tag(11),
            BacnetLearnAsnType::DateTimeOrOther
        );
        assert_eq!(
            BacnetLearnAsnType::from_niagara_tag(-2),
            BacnetLearnAsnType::Array
        );
        assert_eq!(
            BacnetLearnAsnType::from_niagara_tag(-3),
            BacnetLearnAsnType::NoLearnTypes
        );
    }

    #[test]
    fn bacnet_learn_types_follow_pointlearn_asn_and_object_type_rules() {
        let ai_real = bacnet_learn_point_types(BacnetLearnEvidence {
            object_type: 0,
            asn_type: BacnetLearnAsnType::RealOrDouble,
            property_is_binary_pv: false,
            array_index: None,
        })
        .unwrap();
        assert_eq!(
            ai_real,
            vec![
                BacnetLearnPointType::NumericPoint,
                BacnetLearnPointType::NumericWritable,
                BacnetLearnPointType::StringPoint,
                BacnetLearnPointType::StringWritable,
            ]
        );

        let ao_real = bacnet_learn_point_types(BacnetLearnEvidence {
            object_type: 1,
            asn_type: BacnetLearnAsnType::RealOrDouble,
            property_is_binary_pv: false,
            array_index: None,
        })
        .unwrap();
        assert!(ao_real.contains(&BacnetLearnPointType::NumericWritable));

        let binary_enum = bacnet_learn_point_types(BacnetLearnEvidence {
            object_type: 3,
            asn_type: BacnetLearnAsnType::Enumerated,
            property_is_binary_pv: true,
            array_index: None,
        })
        .unwrap();
        assert!(binary_enum.contains(&BacnetLearnPointType::BooleanPoint));
        assert!(binary_enum.contains(&BacnetLearnPointType::EnumPoint));

        assert!(bacnet_learn_point_types(BacnetLearnEvidence {
            object_type: 0,
            asn_type: BacnetLearnAsnType::Array,
            property_is_binary_pv: false,
            array_index: Some(0),
        })
        .is_none());
    }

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
    fn modbus_manager_offers_different_point_types_for_client_and_slave() {
        let client = modbus_point_manager_new_types(false);
        let slave = modbus_point_manager_new_types(true);
        assert!(client.contains(&ModbusManagerPointType::StringPoint));
        assert!(client.contains(&ModbusManagerPointType::EnumBitsWritable));
        assert!(!slave.contains(&ModbusManagerPointType::StringPoint));
        assert!(!slave.contains(&ModbusManagerPointType::EnumBitsWritable));
        assert!(slave.contains(&ModbusManagerPointType::RegisterBitPoint));
    }

    #[test]
    fn modbus_frozen_enum_ordinals_match_niagara_runtime() {
        assert_eq!(ModbusRegisterType::Holding as u8, 0);
        assert_eq!(ModbusRegisterType::Input as u8, 1);
        assert_eq!(ModbusDataType::IntegerType as u8, 0);
        assert_eq!(ModbusDataType::LongType as u8, 1);
        assert_eq!(ModbusDataType::FloatType as u8, 2);
        assert_eq!(ModbusDataType::SignedInteger as u8, 3);
        assert_eq!(ModbusDataType::UnsignedLong as u8, 4);
        assert_eq!(ModbusStatusType::Coil as u8, 0);
        assert_eq!(ModbusStatusType::Input as u8, 1);
        assert_eq!(ModbusAddressFormat::Hex as u8, 0);
        assert_eq!(ModbusAddressFormat::Decimal as u8, 1);
        assert_eq!(ModbusAddressFormat::Modbus as u8, 2);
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
            [
                coil.protocol_offset,
                status.protocol_offset,
                input.protocol_offset,
                holding.protocol_offset
            ],
            [0, 0, 0, 0]
        );
        let zero = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "0").unwrap();
        assert_eq!(zero.protocol_offset, -1);
        let ten_thousand = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "10000").unwrap();
        let twenty_thousand =
            ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "20000").unwrap();
        let thirty_thousand =
            ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "30000").unwrap();
        let forty_thousand =
            ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "40000").unwrap();
        assert_eq!(
            [
                ten_thousand.protocol_offset,
                twenty_thousand.protocol_offset,
                thirty_thousand.protocol_offset,
                forty_thousand.protocol_offset
            ],
            [9_999, 9_999, 9_999, 9_999]
        );
    }

    #[test]
    fn modbus_validity_and_point_classification_match_bflex_address() {
        for address in [
            "0", "10000", "20000", "25000", "29999", "30000", "40000", "49999",
        ] {
            assert!(
                ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, address).is_ok(),
                "Niagara BFlexAddress accepts {address}"
            );
        }
        assert_eq!(
            ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "50000"),
            Err(ModbusAddressError::ReservedModbusRange)
        );
        let digital_other = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "20000").unwrap();
        let analog_other = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "30000").unwrap();
        let boundary_40000 =
            ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "40000").unwrap();
        assert!(digital_other
            .validate_for_point(ModbusPointKind::BooleanRead, false)
            .is_ok());
        assert_eq!(digital_other.space, ModbusAddressSpace::DigitalOther);
        assert!(digital_other
            .validate_for_point(ModbusPointKind::BooleanWrite, false)
            .is_err());
        assert!(analog_other
            .validate_for_point(ModbusPointKind::NumericRead, false)
            .is_ok());
        assert!(boundary_40000
            .validate_for_point(ModbusPointKind::NumericRead, false)
            .is_ok());
    }

    #[test]
    fn modbus_point_types_follow_niagara_read_write_address_rules() {
        let input = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "30001").unwrap();
        let holding = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "40001").unwrap();
        let coil = ModbusFlexAddress::parse(ModbusAddressFormat::Modbus, "00001").unwrap();

        assert!(input
            .validate_for_point(ModbusPointKind::NumericRead, false)
            .is_ok());
        assert!(input
            .validate_for_point(ModbusPointKind::NumericWrite, false)
            .is_err());
        assert!(input
            .validate_for_point(ModbusPointKind::NumericWrite, true)
            .is_ok());
        assert!(holding
            .validate_for_point(ModbusPointKind::NumericWrite, false)
            .is_ok());
        assert!(coil
            .validate_for_point(ModbusPointKind::BooleanRead, false)
            .is_ok());
        assert!(coil
            .validate_for_point(ModbusPointKind::BooleanWrite, false)
            .is_ok());
        assert!(holding
            .validate_for_point(ModbusPointKind::BooleanWrite, false)
            .is_err());
    }

    #[test]
    fn non_modbus_address_formats_remain_raw_addresses() {
        let hex = ModbusFlexAddress::parse(ModbusAddressFormat::Hex, "00FF").unwrap();
        let decimal = ModbusFlexAddress::parse(ModbusAddressFormat::Decimal, "70000").unwrap();
        assert_eq!(hex.protocol_offset, 255);
        assert_eq!(decimal.protocol_offset, 70_000);
        assert_eq!(hex.space, ModbusAddressSpace::Raw);
        assert_eq!(decimal.space, ModbusAddressSpace::Raw);
    }
}

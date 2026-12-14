//! Versioned Modbus physical-to-engineering point mapping contract.
//!
//! The C worker acquires raw protocol values only. This contract defines the
//! stable physical address and decoding metadata; Station Runtime executes it.
//! It deliberately does not enable physical writes or own polling execution.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MODBUS_MAPPING_SCHEMA_VERSION: u16 = 1;
pub const MAX_MODBUS_MAPPINGS: usize = 100_000;
pub const MAX_MODBUS_PDU_ADDRESS: u16 = 65_535;
pub const MODBUS_POINT_MAPPING_PREFIX: &str = "modbus-point:v1:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegisterSpace {
    Coil,
    DiscreteInput,
    HoldingRegister,
    InputRegister,
}

impl RegisterSpace {
    pub const fn function_code(self) -> u8 {
        match self {
            Self::Coil => 1,
            Self::DiscreteInput => 2,
            Self::HoldingRegister => 3,
            Self::InputRegister => 4,
        }
    }

    pub const fn is_bit_space(self) -> bool {
        matches!(self, Self::Coil | Self::DiscreteInput)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModbusValueType {
    Bool,
    U16,
    I16,
    U32,
    I32,
    F32,
    U64,
    I64,
    F64,
}

impl ModbusValueType {
    pub const fn byte_len(self) -> usize {
        match self {
            Self::Bool => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::I32 | Self::F32 => 4,
            Self::U64 | Self::I64 | Self::F64 => 8,
        }
    }

    pub const fn register_count(self) -> u16 {
        (self.byte_len() as u16).div_ceil(2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByteWordOrder {
    BigEndian,
    LittleEndian,
    WordSwapBigEndian,
    WordSwapLittleEndian,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PollRate {
    Fast,
    Normal,
    Slow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressNotation {
    ModbusOneBased,
    Hex,
    DecimalZeroBased,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicalAddress {
    pub unit_id: u8,
    pub space: RegisterSpace,
    /// Canonical zero-based PDU address. Never store 40001/30001 notation here.
    pub pdu_address: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BitSlice {
    pub beginning_bit: u8,
    pub number_of_bits: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PhysicalRange {
    first: u16,
    last: u16,
    bit_slice: Option<BitSlice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModbusPointMapping {
    pub point_id: String,
    pub physical: PhysicalAddress,
    pub value_type: ModbusValueType,
    pub byte_word_order: ByteWordOrder,
    pub bit_slice: Option<BitSlice>,
    pub scale: f64,
    pub offset: f64,
    pub poll_rate: PollRate,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModbusMappingContract {
    pub schema_version: u16,
    pub mappings: Vec<ModbusPointMapping>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModbusMappingError {
    UnsupportedSchemaVersion,
    TooManyMappings,
    InvalidPointId,
    PointNotFound,
    PointOwnedByDifferentDriver,
    PointTypeMismatch,
    DuplicatePointId,
    InvalidUnitId,
    BitSliceRequiresRegister,
    InvalidBitSlice,
    BitSliceOverlap,
    DuplicatePhysicalMapping,
    BitfieldAndScalarConflict,
    NonFiniteConversion,
    InvalidAddress,
    AddressSpacePrefixMismatch,
    InsufficientRawData,
    InvalidBooleanValue,
    IntegerPrecisionLoss,
    NonFiniteDecodedValue,
}

impl ModbusPointMapping {
    /// Persist the complete typed physical mapping inside the canonical
    /// Station Point source_binding field using an explicit version prefix.
    pub fn encode_source_binding(&self) -> Result<String, ModbusMappingError> {
        ModbusMappingContract {
            schema_version: MODBUS_MAPPING_SCHEMA_VERSION,
            mappings: vec![self.clone()],
        }
        .validate()?;
        let json = serde_json::to_string(self).map_err(|_| ModbusMappingError::InvalidPointId)?;
        Ok(format!("{MODBUS_POINT_MAPPING_PREFIX}{json}"))
    }

    pub fn decode_source_binding(value: &str) -> Result<Self, ModbusMappingError> {
        let json = value
            .strip_prefix(MODBUS_POINT_MAPPING_PREFIX)
            .ok_or(ModbusMappingError::InvalidPointId)?;
        let mapping: Self =
            serde_json::from_str(json).map_err(|_| ModbusMappingError::InvalidPointId)?;
        ModbusMappingContract {
            schema_version: MODBUS_MAPPING_SCHEMA_VERSION,
            mappings: vec![mapping.clone()],
        }
        .validate()?;
        Ok(mapping)
    }
}

impl ModbusMappingContract {
    /// Validate every physical mapping against the canonical Station Point set.
    /// The caller must pass the driver that owns this mapping resource; mappings
    /// cannot bind points belonging to another protocol driver.
    pub fn validate_against_station(
        &self,
        points: &[crate::station_model::Point],
        expected_driver_id: &str,
    ) -> Result<(), ModbusMappingError> {
        self.validate()?;
        if expected_driver_id.trim().is_empty() || expected_driver_id.len() > 128 {
            return Err(ModbusMappingError::InvalidPointId);
        }
        for mapping in &self.mappings {
            let point = points
                .iter()
                .find(|point| point.id == mapping.point_id)
                .ok_or(ModbusMappingError::PointNotFound)?;
            match &point.owner {
                crate::station_model::PointOwner::Physical { driver_id, .. }
                    if driver_id == expected_driver_id => {}
                _ => return Err(ModbusMappingError::PointOwnedByDifferentDriver),
            }
            let compatible = matches!(
                (mapping.value_type, point.value_type.scalar),
                (
                    ModbusValueType::Bool,
                    crate::station_model::ScalarType::Bool
                ) | (ModbusValueType::U16, crate::station_model::ScalarType::U32)
                    | (ModbusValueType::I16, crate::station_model::ScalarType::I32)
                    | (ModbusValueType::U32, crate::station_model::ScalarType::U32)
                    | (ModbusValueType::I32, crate::station_model::ScalarType::I32)
                    | (ModbusValueType::F32, crate::station_model::ScalarType::F32)
                    | (ModbusValueType::U64, crate::station_model::ScalarType::U64)
                    | (ModbusValueType::I64, crate::station_model::ScalarType::I64)
                    | (ModbusValueType::F64, crate::station_model::ScalarType::F64)
            );
            if !compatible {
                return Err(ModbusMappingError::PointTypeMismatch);
            }
            if mapping.bit_slice.is_some()
                && !matches!(
                    mapping.value_type,
                    ModbusValueType::Bool | ModbusValueType::U16 | ModbusValueType::I16
                )
            {
                return Err(ModbusMappingError::InvalidBitSlice);
            }
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<(), ModbusMappingError> {
        if self.schema_version != MODBUS_MAPPING_SCHEMA_VERSION {
            return Err(ModbusMappingError::UnsupportedSchemaVersion);
        }
        if self.mappings.len() > MAX_MODBUS_MAPPINGS {
            return Err(ModbusMappingError::TooManyMappings);
        }
        let mut point_ids = BTreeSet::new();
        let mut physical_groups: BTreeMap<PhysicalAddress, Vec<&ModbusPointMapping>> =
            BTreeMap::new();
        let mut physical_ranges: BTreeMap<(u8, RegisterSpace), Vec<PhysicalRange>> =
            BTreeMap::new();
        for mapping in &self.mappings {
            if mapping.point_id.trim().is_empty()
                || mapping.point_id.len() > 128
                || !mapping.point_id.is_ascii()
            {
                return Err(ModbusMappingError::InvalidPointId);
            }
            if !point_ids.insert(mapping.point_id.as_str()) {
                return Err(ModbusMappingError::DuplicatePointId);
            }
            if mapping.physical.unit_id == 0 || mapping.physical.unit_id > 247 {
                return Err(ModbusMappingError::InvalidUnitId);
            }
            if !mapping.scale.is_finite() || !mapping.offset.is_finite() {
                return Err(ModbusMappingError::NonFiniteConversion);
            }
            match mapping.bit_slice {
                Some(bits) => {
                    if mapping.physical.space.is_bit_space() {
                        return Err(ModbusMappingError::BitSliceRequiresRegister);
                    }
                    if bits.number_of_bits == 0
                        || bits.beginning_bit >= 16
                        || bits.number_of_bits > 16
                        || u16::from(bits.beginning_bit) + u16::from(bits.number_of_bits) > 16
                        || !matches!(
                            mapping.value_type,
                            ModbusValueType::Bool | ModbusValueType::U16 | ModbusValueType::I16
                        )
                    {
                        return Err(ModbusMappingError::InvalidBitSlice);
                    }
                }
                None if mapping.physical.space.is_bit_space()
                    && mapping.value_type != ModbusValueType::Bool =>
                {
                    return Err(ModbusMappingError::InvalidBooleanValue);
                }
                None if mapping.physical.space.is_bit_space() => {}
                None if mapping.value_type == ModbusValueType::Bool => {
                    return Err(ModbusMappingError::InvalidBooleanValue);
                }
                None => {}
            }
            let register_count = if mapping.physical.space.is_bit_space() {
                1
            } else {
                mapping.value_type.register_count()
            };
            let last_address = mapping
                .physical
                .pdu_address
                .checked_add(register_count.saturating_sub(1))
                .ok_or(ModbusMappingError::InvalidAddress)?;
            physical_ranges
                .entry((mapping.physical.unit_id, mapping.physical.space))
                .or_default()
                .push(PhysicalRange {
                    first: mapping.physical.pdu_address,
                    last: last_address,
                    bit_slice: mapping.bit_slice,
                });
            physical_groups
                .entry(mapping.physical)
                .or_default()
                .push(mapping);
        }

        for mappings in physical_groups.values() {
            if mappings.len() < 2 {
                continue;
            }
            let mut occupied = 0u16;
            for mapping in mappings {
                let Some(bits) = mapping.bit_slice else {
                    return Err(ModbusMappingError::DuplicatePhysicalMapping);
                };
                let width_mask = if bits.number_of_bits == 16 {
                    u16::MAX
                } else {
                    ((1u32 << bits.number_of_bits) - 1) as u16
                };
                let mask = width_mask << bits.beginning_bit;
                if occupied & mask != 0 {
                    return Err(ModbusMappingError::BitSliceOverlap);
                }
                occupied |= mask;
            }
        }
        for ranges in physical_ranges.values_mut() {
            ranges.sort_by_key(|range| range.first);
            let mut active_start: Option<u16> = None;
            let mut active_end = 0u16;
            let mut active_group_is_bit_slices = false;
            for range in ranges.iter() {
                let starts_new_group = match active_start {
                    Some(_) => range.first > active_end,
                    None => true,
                };
                if starts_new_group {
                    active_start = Some(range.first);
                    active_end = range.last;
                    active_group_is_bit_slices = range.bit_slice.is_some();
                    continue;
                }
                // Multiple bit slices may share exactly one register; their
                // bit masks were checked above. Every other overlap is ambiguous.
                if active_start == Some(active_end)
                    && range.first == active_end
                    && range.last == active_end
                    && active_group_is_bit_slices
                    && range.bit_slice.is_some()
                {
                    continue;
                }
                return Err(ModbusMappingError::DuplicatePhysicalMapping);
            }
        }
        Ok(())
    }
}

/// Convert the three user-facing address notations into one zero-based PDU
/// address. Register-space identity remains separate from the numeric address.
pub fn parse_address(
    input: &str,
    space: RegisterSpace,
    notation: AddressNotation,
) -> Result<u16, ModbusMappingError> {
    let value = match notation {
        AddressNotation::Hex => {
            let digits = input
                .strip_prefix("0x")
                .or_else(|| input.strip_prefix("0X"))
                .ok_or(ModbusMappingError::InvalidAddress)?;
            u16::from_str_radix(digits, 16).map_err(|_| ModbusMappingError::InvalidAddress)?
        }
        AddressNotation::DecimalZeroBased => input
            .parse::<u16>()
            .map_err(|_| ModbusMappingError::InvalidAddress)?,
        AddressNotation::ModbusOneBased => {
            let absolute = input
                .parse::<u32>()
                .map_err(|_| ModbusMappingError::InvalidAddress)?;
            let (base, last) = match space {
                RegisterSpace::Coil => (1, 9999),
                RegisterSpace::DiscreteInput => (10001, 19999),
                RegisterSpace::InputRegister => (30001, 39999),
                RegisterSpace::HoldingRegister => (40001, 49999),
            };
            if !(base..=last).contains(&absolute) {
                return Err(ModbusMappingError::AddressSpacePrefixMismatch);
            }
            u16::try_from(absolute - base).map_err(|_| ModbusMappingError::InvalidAddress)?
        }
    };
    Ok(value)
}

pub fn decode_mapping(
    mapping: &ModbusPointMapping,
    raw: &[u16],
) -> Result<f64, ModbusMappingError> {
    if mapping.physical.space.is_bit_space() {
        let raw_bit = *raw.first().ok_or(ModbusMappingError::InsufficientRawData)?;
        if raw_bit > 1 {
            return Err(ModbusMappingError::InvalidBooleanValue);
        }
        return apply_conversion(
            if raw_bit == 1 { 1.0 } else { 0.0 },
            mapping.scale,
            mapping.offset,
        );
    }
    if let Some(bits) = mapping.bit_slice {
        let register = *raw.first().ok_or(ModbusMappingError::InsufficientRawData)?;
        let mask = if bits.number_of_bits == 16 {
            u16::MAX
        } else {
            ((1u32 << bits.number_of_bits) - 1) as u16
        };
        let value = (register >> bits.beginning_bit) & mask;
        let numeric = match mapping.value_type {
            ModbusValueType::Bool => {
                if value > 1 {
                    return Err(ModbusMappingError::InvalidBooleanValue);
                }
                if value == 0 {
                    0.0
                } else {
                    1.0
                }
            }
            ModbusValueType::U16 => f64::from(value),
            ModbusValueType::I16 => {
                let sign = 1u16 << (bits.number_of_bits - 1);
                if value & sign != 0 {
                    f64::from((value | !mask) as i16)
                } else {
                    f64::from(value as i16)
                }
            }
            _ => return Err(ModbusMappingError::InvalidBitSlice),
        };
        return apply_conversion(numeric, mapping.scale, mapping.offset);
    }

    let needed = mapping.value_type.register_count() as usize;
    if raw.len() < needed {
        return Err(ModbusMappingError::InsufficientRawData);
    }
    let mut bytes = Vec::with_capacity(needed * 2);
    for word in raw.iter().take(needed) {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    match mapping.byte_word_order {
        ByteWordOrder::BigEndian => {}
        ByteWordOrder::LittleEndian => bytes.reverse(),
        ByteWordOrder::WordSwapBigEndian => {
            if bytes.len() >= 4 {
                let half = bytes.len() / 2;
                let (high, low) = bytes.split_at_mut(half);
                high.swap_with_slice(low);
            }
        }
        ByteWordOrder::WordSwapLittleEndian => {
            if bytes.len() >= 4 {
                let half = bytes.len() / 2;
                let (high, low) = bytes.split_at_mut(half);
                high.swap_with_slice(low);
            }
            bytes.reverse();
        }
    }
    let numeric = match mapping.value_type {
        ModbusValueType::Bool => return Err(ModbusMappingError::InvalidBooleanValue),
        ModbusValueType::U16 => f64::from(u16::from_be_bytes(bytes[0..2].try_into().unwrap())),
        ModbusValueType::I16 => f64::from(i16::from_be_bytes(bytes[0..2].try_into().unwrap())),
        ModbusValueType::U32 => f64::from(u32::from_be_bytes(bytes[0..4].try_into().unwrap())),
        ModbusValueType::I32 => f64::from(i32::from_be_bytes(bytes[0..4].try_into().unwrap())),
        ModbusValueType::F32 => f64::from(f32::from_bits(u32::from_be_bytes(
            bytes[0..4].try_into().unwrap(),
        ))),
        ModbusValueType::U64 => {
            let value = u64::from_be_bytes(bytes[0..8].try_into().unwrap());
            if !integer_exactly_representable_as_f64(value) {
                return Err(ModbusMappingError::IntegerPrecisionLoss);
            }
            value as f64
        }
        ModbusValueType::I64 => {
            let value = i64::from_be_bytes(bytes[0..8].try_into().unwrap());
            if !integer_exactly_representable_as_f64(value.unsigned_abs()) {
                return Err(ModbusMappingError::IntegerPrecisionLoss);
            }
            value as f64
        }
        ModbusValueType::F64 => f64::from_bits(u64::from_be_bytes(bytes[0..8].try_into().unwrap())),
    };
    apply_conversion(numeric, mapping.scale, mapping.offset)
}

fn integer_exactly_representable_as_f64(value: u64) -> bool {
    if value == 0 {
        return true;
    }
    let significant_bits = u64::BITS - value.leading_zeros();
    significant_bits <= 53 || value.trailing_zeros() >= significant_bits - 53
}

fn apply_conversion(value: f64, scale: f64, offset: f64) -> Result<f64, ModbusMappingError> {
    let converted = value * scale + offset;
    if !converted.is_finite() {
        return Err(ModbusMappingError::NonFiniteDecodedValue);
    }
    Ok(converted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(address: u16, value_type: ModbusValueType) -> ModbusPointMapping {
        ModbusPointMapping {
            point_id: "point.a".into(),
            physical: PhysicalAddress {
                unit_id: 7,
                space: RegisterSpace::HoldingRegister,
                pdu_address: address,
            },
            value_type,
            byte_word_order: ByteWordOrder::BigEndian,
            bit_slice: None,
            scale: 1.0,
            offset: 0.0,
            poll_rate: PollRate::Normal,
        }
    }

    #[test]
    fn address_notations_normalize_to_same_pdu_address() {
        assert_eq!(
            parse_address(
                "40001",
                RegisterSpace::HoldingRegister,
                AddressNotation::ModbusOneBased
            ),
            Ok(0)
        );
        assert_eq!(
            parse_address(
                "0x0000",
                RegisterSpace::HoldingRegister,
                AddressNotation::Hex
            ),
            Ok(0)
        );
        assert_eq!(
            parse_address(
                "0",
                RegisterSpace::HoldingRegister,
                AddressNotation::DecimalZeroBased
            ),
            Ok(0)
        );
        assert_eq!(
            parse_address(
                "30001",
                RegisterSpace::HoldingRegister,
                AddressNotation::ModbusOneBased
            ),
            Err(ModbusMappingError::AddressSpacePrefixMismatch)
        );
    }

    #[test]
    fn decodes_signed_unsigned_float_and_word_swap_values() {
        assert_eq!(
            decode_mapping(&mapping(0, ModbusValueType::U16), &[215]),
            Ok(215.0)
        );
        assert_eq!(
            decode_mapping(&mapping(0, ModbusValueType::I16), &[0xffff]),
            Ok(-1.0)
        );
        let f = f32::from_bits(0x41ac_0000);
        let mut float = mapping(0, ModbusValueType::F32);
        assert_eq!(decode_mapping(&float, &[0x41ac, 0x0000]), Ok(f64::from(f)));
        float.byte_word_order = ByteWordOrder::WordSwapBigEndian;
        assert_eq!(decode_mapping(&float, &[0x0000, 0x41ac]), Ok(f64::from(f)));
    }

    #[test]
    fn rejects_overlapping_register_ranges_with_different_starts() {
        let mut wide = mapping(0, ModbusValueType::U32);
        let narrow = mapping(1, ModbusValueType::U16);
        wide.point_id = "point.wide".into();
        let contract = ModbusMappingContract {
            schema_version: MODBUS_MAPPING_SCHEMA_VERSION,
            mappings: vec![wide, narrow],
        };
        assert_eq!(
            contract.validate(),
            Err(ModbusMappingError::DuplicatePhysicalMapping)
        );
    }

    #[test]
    fn rejects_noncanonical_boolean_values() {
        let mut coil = mapping(0, ModbusValueType::Bool);
        coil.physical.space = RegisterSpace::Coil;
        assert_eq!(
            decode_mapping(&coil, &[2]),
            Err(ModbusMappingError::InvalidBooleanValue)
        );

        let mut field = mapping(0, ModbusValueType::Bool);
        field.bit_slice = Some(BitSlice {
            beginning_bit: 0,
            number_of_bits: 2,
        });
        assert_eq!(
            decode_mapping(&field, &[2]),
            Err(ModbusMappingError::InvalidBooleanValue)
        );
    }

    #[test]
    fn preserves_only_exactly_representable_64_bit_integer_values() {
        let mut unsigned = mapping(0, ModbusValueType::U64);
        assert_eq!(
            decode_mapping(&unsigned, &[0x0020, 0, 0, 0]),
            Ok(9_007_199_254_740_992.0)
        );
        assert_eq!(
            decode_mapping(&unsigned, &[0x0040, 0, 0, 0]),
            Ok(18_014_398_509_481_984.0)
        );
        assert_eq!(
            decode_mapping(&unsigned, &[0x0020, 0, 0, 1]),
            Err(ModbusMappingError::IntegerPrecisionLoss)
        );

        unsigned.value_type = ModbusValueType::I64;
        assert_eq!(
            decode_mapping(&unsigned, &[0x8000, 0, 0, 0]),
            Ok(-9_223_372_036_854_775_808.0)
        );
        assert_eq!(
            decode_mapping(&unsigned, &[0xffdf, 0xffff, 0xffff, 0xffff]),
            Err(ModbusMappingError::IntegerPrecisionLoss)
        );
    }

    #[test]
    fn validates_register_range_boundaries_and_separate_physical_domains() {
        let mut last_valid = mapping(65_532, ModbusValueType::U64);
        assert_eq!(
            ModbusMappingContract {
                schema_version: 1,
                mappings: vec![last_valid.clone()],
            }
            .validate(),
            Ok(())
        );
        last_valid.physical.pdu_address = 65_533;
        assert_eq!(
            ModbusMappingContract {
                schema_version: 1,
                mappings: vec![last_valid],
            }
            .validate(),
            Err(ModbusMappingError::InvalidAddress)
        );

        let mut other_unit = mapping(0, ModbusValueType::U32);
        other_unit.point_id = "point.other_unit".into();
        other_unit.physical.unit_id = 8;
        let mut other_space = mapping(0, ModbusValueType::U32);
        other_space.point_id = "point.other_space".into();
        other_space.physical.space = RegisterSpace::InputRegister;
        assert_eq!(
            ModbusMappingContract {
                schema_version: 1,
                mappings: vec![mapping(0, ModbusValueType::U32), other_unit, other_space],
            }
            .validate(),
            Ok(())
        );
    }

    #[test]
    fn decodes_u64_using_each_supported_word_order() {
        let mut value = mapping(0, ModbusValueType::U64);
        assert_eq!(decode_mapping(&value, &[0, 0, 0, 42]), Ok(42.0));

        value.byte_word_order = ByteWordOrder::LittleEndian;
        assert_eq!(decode_mapping(&value, &[0x2a00, 0, 0, 0]), Ok(42.0));

        value.byte_word_order = ByteWordOrder::WordSwapBigEndian;
        assert_eq!(decode_mapping(&value, &[0, 42, 0, 0]), Ok(42.0));

        value.byte_word_order = ByteWordOrder::WordSwapLittleEndian;
        assert_eq!(decode_mapping(&value, &[0, 0, 0x2a00, 0]), Ok(42.0));
    }

    #[test]
    fn coil_and_discrete_input_apply_scale_and_offset() {
        let mut coil = mapping(0, ModbusValueType::Bool);
        coil.physical.space = RegisterSpace::Coil;
        coil.scale = 2.5;
        coil.offset = -1.0;
        assert_eq!(decode_mapping(&coil, &[1]), Ok(1.5));
        assert_eq!(decode_mapping(&coil, &[0]), Ok(-1.0));
        coil.physical.space = RegisterSpace::DiscreteInput;
        assert_eq!(decode_mapping(&coil, &[1]), Ok(1.5));
    }

    #[test]
    fn decodes_multiple_non_overlapping_bitfields_from_one_register() {
        let mut first = mapping(0, ModbusValueType::U16);
        first.bit_slice = Some(BitSlice {
            beginning_bit: 0,
            number_of_bits: 1,
        });
        let mut second = mapping(0, ModbusValueType::U16);
        second.point_id = "point.b".into();
        second.bit_slice = Some(BitSlice {
            beginning_bit: 4,
            number_of_bits: 3,
        });
        let contract = ModbusMappingContract {
            schema_version: 1,
            mappings: vec![first.clone(), second.clone()],
        };
        assert_eq!(contract.validate(), Ok(()));
        assert_eq!(decode_mapping(&first, &[0b0111_0001]), Ok(1.0));
        assert_eq!(decode_mapping(&second, &[0b0111_0001]), Ok(7.0));
    }

    #[test]
    fn rejects_overlapping_bitfields_duplicate_ids_and_non_finite_scale() {
        let mut first = mapping(0, ModbusValueType::U16);
        first.bit_slice = Some(BitSlice {
            beginning_bit: 0,
            number_of_bits: 4,
        });
        let mut second = first.clone();
        second.point_id = "point.b".into();
        second.bit_slice = Some(BitSlice {
            beginning_bit: 3,
            number_of_bits: 2,
        });
        assert_eq!(
            ModbusMappingContract {
                schema_version: 1,
                mappings: vec![first.clone(), second],
            }
            .validate(),
            Err(ModbusMappingError::BitSliceOverlap)
        );
        let mut invalid = first;
        invalid.scale = f64::NAN;
        assert_eq!(
            ModbusMappingContract {
                schema_version: 1,
                mappings: vec![invalid],
            }
            .validate(),
            Err(ModbusMappingError::NonFiniteConversion)
        );
    }

    #[test]
    fn versioned_source_binding_round_trips_and_rejects_unknown_prefix() {
        let mapping = mapping(42, ModbusValueType::F32);
        let encoded = mapping.encode_source_binding().unwrap();
        assert_eq!(
            ModbusPointMapping::decode_source_binding(&encoded).unwrap(),
            mapping
        );
        assert_eq!(
            ModbusPointMapping::decode_source_binding("raw-address:42"),
            Err(ModbusMappingError::InvalidPointId)
        );
    }

    #[test]
    fn rejects_short_payloads_and_non_finite_float() {
        assert_eq!(
            decode_mapping(&mapping(0, ModbusValueType::U32), &[1]),
            Err(ModbusMappingError::InsufficientRawData)
        );
        assert_eq!(
            decode_mapping(&mapping(0, ModbusValueType::F32), &[0x7f80, 0]),
            Err(ModbusMappingError::NonFiniteDecodedValue)
        );
    }
}

//! Niagara BFlexAddress behavior reconstructed from its compiled bytecode.

use crate::enums::AddressFormat;
use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AddressClass {
    Coil,
    DiscreteInput,
    InputRegister,
    HoldingRegister,
    Unclassified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressError {
    MissingFormatSeparator,
    UnknownFormat(String),
    EmptyAddress,
    InvalidNumber {
        format: AddressFormat,
        value: String,
    },
    AddressOutOfRange {
        format: AddressFormat,
        value: i32,
    },
    UnsupportedModbusRange(i32),
}

impl fmt::Display for AddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingFormatSeparator => write!(f, "expected '<format>:<address>'"),
            Self::UnknownFormat(value) => write!(f, "unknown address format '{value}'"),
            Self::EmptyAddress => write!(f, "address is empty"),
            Self::InvalidNumber { format, value } => {
                write!(f, "'{value}' is not a valid {} address", format.tag())
            }
            Self::AddressOutOfRange { format, value } => {
                write!(f, "{value} is outside the {} address range", format.tag())
            }
            Self::UnsupportedModbusRange(value) => write!(
                f,
                "Modbus reference {value} is not in a supported 0x/1x/3x/4x range"
            ),
        }
    }
}

impl std::error::Error for AddressError {}

/// Niagara's structured address: address format plus the original textual value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FlexAddress {
    format: AddressFormat,
    address: String,
}

impl Default for FlexAddress {
    fn default() -> Self {
        Self::new(AddressFormat::Hex, "0")
    }
}

impl FlexAddress {
    pub fn new(format: AddressFormat, address: impl Into<String>) -> Self {
        Self {
            format,
            address: address.into(),
        }
    }

    /// Parses Niagara's serialized format:value form.
    pub fn parse_flex(value: &str) -> Result<Self, AddressError> {
        let (tag, address) = value
            .split_once(':')
            .ok_or(AddressError::MissingFormatSeparator)?;
        let format = AddressFormat::parse_tag(tag)
            .ok_or_else(|| AddressError::UnknownFormat(tag.to_owned()))?;
        Ok(Self::new(format, address))
    }

    pub const fn format(&self) -> AddressFormat {
        self.format
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn flex_string(&self) -> String {
        format!("{}:{}", self.format.tag(), self.address)
    }

    fn numeric_value(&self) -> Result<i32, AddressError> {
        if self.address.is_empty() {
            return Err(AddressError::EmptyAddress);
        }
        let parsed = match self.format {
            AddressFormat::Hex => i32::from_str_radix(&self.address, 16),
            AddressFormat::Decimal | AddressFormat::Modbus => self.address.parse::<i32>(),
        };
        parsed.map_err(|_| AddressError::InvalidNumber {
            format: self.format,
            value: self.address.clone(),
        })
    }

    /// Mirrors Niagara isValid(): this is intentionally broader than the setter gate.
    pub fn is_valid(&self) -> bool {
        let Ok(value) = self.numeric_value() else {
            return false;
        };
        value >= 0
            && match self.format {
                AddressFormat::Modbus => value < 50_000,
                AddressFormat::Hex | AddressFormat::Decimal => true,
            }
    }

    /// Mirrors setAddressFromString(): validates, pads, and truncates to Niagara width.
    /// The original bytecode accepts negative values in this setter even though
    /// isValid() rejects them; this oddity is retained for behavioral compatibility.
    pub fn set_address_from_string(&mut self, value: &str) -> Result<(), AddressError> {
        if value.is_empty() {
            return Err(AddressError::EmptyAddress);
        }
        let parsed = match self.format {
            AddressFormat::Hex => i32::from_str_radix(value, 16),
            AddressFormat::Decimal | AddressFormat::Modbus => value.parse::<i32>(),
        }
        .map_err(|_| AddressError::InvalidNumber {
            format: self.format,
            value: value.to_owned(),
        })?;

        if self.format == AddressFormat::Modbus {
            let supported = (parsed < 20_000 && parsed != 0 && parsed != 10_000)
                || (parsed >= 30_000
                    && parsed < 50_000
                    && parsed != 30_000
                    && parsed != 40_000);
            if !supported {
                return Err(AddressError::UnsupportedModbusRange(parsed));
            }
        }

        if parsed > 65_535 {
            return Err(AddressError::AddressOutOfRange {
                format: self.format,
                value: parsed,
            });
        }
        let width = if self.format == AddressFormat::Hex {
            4
        } else {
            5
        };
        let padded = format!("{:0>width$}", value, width = width);
        self.address = padded[padded.len() - width..].to_owned();
        Ok(())
    }

    /// Mirrors Niagara setAddressFromInt(): hexadecimal only for Hex format,
    /// decimal text for Decimal and Modbus formats; no width padding is applied.
    pub fn set_address_from_int(&mut self, value: i32) {
        self.address = match self.format {
            AddressFormat::Hex => format!("{value:x}"),
            AddressFormat::Decimal | AddressFormat::Modbus => value.to_string(),
        };
    }

    fn modbus_value(&self) -> Option<i32> {
        if self.format != AddressFormat::Modbus {
            return None;
        }
        self.numeric_value().ok()
    }

    /// Mirrors BFlexAddress.isModbusAnalogAddress().
    pub fn is_modbus_analog_address(&self) -> bool {
        matches!(self.modbus_value(), Some(value) if value > 30_000 && value < 50_000)
    }

    /// Mirrors BFlexAddress.isModbusDigitalAddress(). Note Niagara includes
    /// the otherwise unclassified 2xxxx band in this broad digital predicate.
    pub fn is_modbus_digital_address(&self) -> bool {
        matches!(self.modbus_value(), Some(value) if (0..30_000).contains(&value))
    }

    /// Mirrors BFlexAddress.isModbusHoldingAddress().
    pub fn is_modbus_holding_address(&self) -> bool {
        matches!(self.modbus_value(), Some(value) if value > 40_000 && value < 50_000)
    }

    /// Mirrors BFlexAddress.isModbusInputAddress().
    pub fn is_modbus_input_address(&self) -> bool {
        matches!(self.modbus_value(), Some(value) if value > 30_000 && value < 40_000)
    }

    /// Mirrors BFlexAddress.isModbusCoilAddress().
    pub fn is_modbus_coil_address(&self) -> bool {
        matches!(self.modbus_value(), Some(value) if (0..10_000).contains(&value))
    }

    /// Mirrors BFlexAddress.isModbusStatusAddress().
    pub fn is_modbus_status_address(&self) -> bool {
        matches!(self.modbus_value(), Some(value) if value > 10_000 && value < 20_000)
    }

    /// Mirrors getDataAddress(), including 1-based Modbus reference normalization.
    pub fn data_address(&self) -> Result<i32, AddressError> {
        let value = self.numeric_value()?;
        Ok(match self.format {
            AddressFormat::Hex | AddressFormat::Decimal => value,
            AddressFormat::Modbus if value > 40_000 => value - 40_001,
            AddressFormat::Modbus if value > 30_000 => value - 30_001,
            AddressFormat::Modbus if value > 20_000 => value - 20_001,
            AddressFormat::Modbus if value > 10_000 => value - 10_001,
            AddressFormat::Modbus => value - 1,
        })
    }

    /// Mirrors getDataAddressNoModbusAltering().
    pub fn data_address_unmodified(&self) -> Result<i32, AddressError> {
        self.numeric_value()
    }

    pub fn classify(&self) -> AddressClass {
        if self.format != AddressFormat::Modbus {
            return AddressClass::Unclassified;
        }
        match self.numeric_value() {
            Ok(v) if (0..10_000).contains(&v) => AddressClass::Coil,
            Ok(v) if (10_001..20_000).contains(&v) => AddressClass::DiscreteInput,
            Ok(v) if (30_001..40_000).contains(&v) => AddressClass::InputRegister,
            Ok(v) if (40_001..50_000).contains(&v) => AddressClass::HoldingRegister,
            _ => AddressClass::Unclassified,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_serializes_niagara_flex_address() {
        let address = FlexAddress::parse_flex("modbus:40001").unwrap();
        assert_eq!(address.flex_string(), "modbus:40001");
        assert_eq!(address.data_address().unwrap(), 0);
        assert_eq!(address.classify(), AddressClass::HoldingRegister);
    }

    #[test]
    fn normalizes_each_supported_modbus_reference_family() {
        for (reference, class) in [
            ("00001", AddressClass::Coil),
            ("10001", AddressClass::DiscreteInput),
            ("30001", AddressClass::InputRegister),
            ("40001", AddressClass::HoldingRegister),
        ] {
            let mut address = FlexAddress::new(AddressFormat::Modbus, "1");
            address.set_address_from_string(reference).unwrap();
            assert_eq!(address.data_address().unwrap(), 0);
            assert_eq!(address.classify(), class);
        }
    }

    #[test]
    fn setter_rejects_reserved_2x_range_and_boundaries() {
        for value in [
            "00000", "10000", "20000", "25000", "30000", "40000", "50000",
        ] {
            let mut address = FlexAddress::new(AddressFormat::Modbus, "1");
            assert!(address.set_address_from_string(value).is_err(), "{value}");
        }
    }

    #[test]
    fn niagara_is_valid_is_broader_than_setter_gate() {
        let address = FlexAddress::new(AddressFormat::Modbus, "25000");
        assert!(address.is_valid());
        let mut normalized = address;
        assert!(normalized.set_address_from_string("25000").is_err());
    }

    #[test]
    fn negative_setter_quirk_is_preserved_but_validity_rejects_it() {
        let mut address = FlexAddress::new(AddressFormat::Modbus, "1");
        address.set_address_from_string("-1").unwrap();
        assert_eq!(address.address(), "000-1");
        assert!(!address.is_valid());
    }

    #[test]
    fn broad_digital_predicate_includes_2x_but_specific_types_do_not() {
        let address = FlexAddress::new(AddressFormat::Modbus, "25000");
        assert!(address.is_modbus_digital_address());
        assert!(!address.is_modbus_coil_address());
        assert!(!address.is_modbus_status_address());
        assert_eq!(address.classify(), AddressClass::Unclassified);
    }

    #[test]
    fn modbus_family_predicates_match_niagara_boundaries() {
        let coil = FlexAddress::new(AddressFormat::Modbus, "9999");
        assert!(coil.is_modbus_coil_address());
        assert!(coil.is_modbus_digital_address());

        let status = FlexAddress::new(AddressFormat::Modbus, "10001");
        assert!(status.is_modbus_status_address());
        assert!(status.is_modbus_digital_address());

        let input = FlexAddress::new(AddressFormat::Modbus, "30001");
        assert!(input.is_modbus_analog_address());
        assert!(input.is_modbus_input_address());

        let holding = FlexAddress::new(AddressFormat::Modbus, "40001");
        assert!(holding.is_modbus_analog_address());
        assert!(holding.is_modbus_holding_address());
    }

    #[test]
    fn decimal_and_hex_are_not_modbus_reference_offsets() {
        let decimal = FlexAddress::new(AddressFormat::Decimal, "40001");
        let hex = FlexAddress::new(AddressFormat::Hex, "9c41");
        assert_eq!(decimal.data_address().unwrap(), 40_001);
        assert_eq!(hex.data_address().unwrap(), 40_001);
    }
}

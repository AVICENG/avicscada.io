//! Core enum contracts registered by Niagara modbusCore-rt.jar.

/// Niagara BAddressFormatEnum: hex, decimal, modbus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AddressFormat {
    #[default]
    Hex,
    Decimal,
    Modbus,
}

impl AddressFormat {
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Hex => "hex",
            Self::Decimal => "decimal",
            Self::Modbus => "modbus",
        }
    }

    pub fn parse_tag(value: &str) -> Option<Self> {
        match value {
            "hex" => Some(Self::Hex),
            "decimal" => Some(Self::Decimal),
            "modbus" => Some(Self::Modbus),
            _ => None,
        }
    }
}

/// Niagara BRegisterTypesEnum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RegisterKind {
    #[default]
    HoldingRegister,
    InputRegister,
    DiscreteCoil,
    DiscreteInput,
}

impl RegisterKind {
    /// Modbus function code associated with the registered register kind.
    pub const fn function_code(self) -> u8 {
        match self {
            Self::HoldingRegister => 3,
            Self::InputRegister => 4,
            Self::DiscreteCoil => 1,
            Self::DiscreteInput => 2,
        }
    }

    pub const fn is_bit_access(self) -> bool {
        matches!(self, Self::DiscreteCoil | Self::DiscreteInput)
    }
}

/// Niagara BDataTypeEnum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DataType {
    #[default]
    Integer,
    Long,
    Float,
    SignedInteger,
    UnsignedLong,
}

/// Niagara BReplaceExistingEnum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ReplaceExistingMode {
    ReplaceExistingEntries = 0,
    AppendToExistingEntries = 1,
}

impl ReplaceExistingMode {
    pub const fn from_niagara_ordinal(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::ReplaceExistingEntries),
            1 => Some(Self::AppendToExistingEntries),
            _ => None,
        }
    }
}

/// Niagara BDataByteOrderEnum; order1032 is the declared default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DataByteOrder {
    #[default]
    Order1032,
    Order3210,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_format_tags_match_niagara_names() {
        assert_eq!(AddressFormat::Hex.tag(), "hex");
        assert_eq!(AddressFormat::Decimal.tag(), "decimal");
        assert_eq!(AddressFormat::Modbus.tag(), "modbus");
        assert_eq!(
            AddressFormat::parse_tag("modbus"),
            Some(AddressFormat::Modbus)
        );
        assert_eq!(AddressFormat::parse_tag("HEX"), None);
    }

    #[test]
    fn register_kinds_map_to_standard_function_codes() {
        assert_eq!(RegisterKind::HoldingRegister.function_code(), 3);
        assert_eq!(RegisterKind::InputRegister.function_code(), 4);
        assert_eq!(RegisterKind::DiscreteCoil.function_code(), 1);
        assert_eq!(RegisterKind::DiscreteInput.function_code(), 2);
    }
}

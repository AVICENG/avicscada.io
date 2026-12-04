//! AVIC canonical FBD type-system foundation.
//!
//! This crate is part of the Engineering Core, not the Station Runtime or
//! Supervisor. It validates immutable block/port contracts; it does not
//! execute graphs, schedule control tasks, or issue physical commands.

use std::collections::BTreeSet;

pub const FBD_TYPE_SCHEMA_VERSION: u16 = 1;
pub const MAX_TYPE_ID_BYTES: usize = 128;
pub const MAX_PORT_ID_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScalarType {
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dimension {
    Dimensionless,
    Temperature,
    Pressure,
    Flow,
    Length,
    Time,
    ElectricalCurrent,
    Voltage,
    Power,
    Energy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    None,
    Celsius,
    Kelvin,
    Fahrenheit,
    Pascal,
    Kilopascal,
    Bar,
    Percent,
    CubicMetersPerHour,
    Meters,
    Seconds,
    Minutes,
    Amperes,
    Volts,
    Watts,
    Kilowatts,
    WattHours,
    KilowattHours,
}

impl Unit {
    pub const fn dimension(self) -> Dimension {
        match self {
            Self::None | Self::Percent => Dimension::Dimensionless,
            Self::Celsius | Self::Kelvin | Self::Fahrenheit => Dimension::Temperature,
            Self::Pascal | Self::Kilopascal | Self::Bar => Dimension::Pressure,
            Self::CubicMetersPerHour => Dimension::Flow,
            Self::Meters => Dimension::Length,
            Self::Seconds | Self::Minutes => Dimension::Time,
            Self::Amperes => Dimension::ElectricalCurrent,
            Self::Volts => Dimension::Voltage,
            Self::Watts | Self::Kilowatts => Dimension::Power,
            Self::WattHours | Self::KilowattHours => Dimension::Energy,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortDirection {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputCardinality {
    RequiredSingle,
    OptionalSingle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortType {
    pub scalar: ScalarType,
    pub unit: Unit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortDescriptor {
    pub id: String,
    pub direction: PortDirection,
    pub value_type: PortType,
    pub cardinality: Option<InputCardinality>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockTypeDescriptor {
    pub type_id: String,
    pub version: u32,
    pub ports: Vec<PortDescriptor>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeSystemError {
    InvalidTypeId,
    InvalidVersion,
    InvalidPortId,
    DuplicatePortId(String),
    OutputHasInputCardinality(String),
    InputMissingCardinality(String),
    UnitDimensionMismatch { source: Unit, target: Unit },
    ScalarTypeMismatch { source: ScalarType, target: ScalarType },
    WrongPortDirection,
}

fn valid_id(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b))
}

impl BlockTypeDescriptor {
    /// Validate a versioned immutable block interface before it enters the registry.
    pub fn validate(&self) -> Result<(), TypeSystemError> {
        if !valid_id(&self.type_id, MAX_TYPE_ID_BYTES) {
            return Err(TypeSystemError::InvalidTypeId);
        }
        if self.version == 0 {
            return Err(TypeSystemError::InvalidVersion);
        }

        let mut ids = BTreeSet::new();
        for port in &self.ports {
            if !valid_id(&port.id, MAX_PORT_ID_BYTES) {
                return Err(TypeSystemError::InvalidPortId);
            }
            if !ids.insert(port.id.as_str()) {
                return Err(TypeSystemError::DuplicatePortId(port.id.clone()));
            }
            match (port.direction, port.cardinality) {
                (PortDirection::Input, None) => {
                    return Err(TypeSystemError::InputMissingCardinality(port.id.clone()))
                }
                (PortDirection::Output, Some(_)) => {
                    return Err(TypeSystemError::OutputHasInputCardinality(port.id.clone()))
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Compatibility is deliberately exact for scalar type and dimensional for units.
/// Conversion between units must be represented by an explicit conversion block.
pub fn validate_connection(
    source: &PortDescriptor,
    target: &PortDescriptor,
) -> Result<(), TypeSystemError> {
    if source.direction != PortDirection::Output || target.direction != PortDirection::Input {
        return Err(TypeSystemError::WrongPortDirection);
    }
    if source.value_type.scalar != target.value_type.scalar {
        return Err(TypeSystemError::ScalarTypeMismatch {
            source: source.value_type.scalar,
            target: target.value_type.scalar,
        });
    }
    if source.value_type.unit.dimension() != target.value_type.unit.dimension() {
        return Err(TypeSystemError::UnitDimensionMismatch {
            source: source.value_type.unit,
            target: target.value_type.unit,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(
        id: &str,
        direction: PortDirection,
        scalar: ScalarType,
        unit: Unit,
        cardinality: Option<InputCardinality>,
    ) -> PortDescriptor {
        PortDescriptor {
            id: id.into(),
            direction,
            value_type: PortType { scalar, unit },
            cardinality,
        }
    }

    #[test]
    fn block_descriptor_requires_unique_ids_and_valid_direction_metadata() {
        let valid = BlockTypeDescriptor {
            type_id: "avic.logic.and".into(),
            version: 1,
            ports: vec![
                port(
                    "a",
                    PortDirection::Input,
                    ScalarType::Bool,
                    Unit::None,
                    Some(InputCardinality::RequiredSingle),
                ),
                port("out", PortDirection::Output, ScalarType::Bool, Unit::None, None),
            ],
        };
        assert_eq!(valid.validate(), Ok(()));

        let mut duplicate = valid.clone();
        duplicate.ports.push(duplicate.ports[0].clone());
        assert_eq!(
            duplicate.validate(),
            Err(TypeSystemError::DuplicatePortId("a".into()))
        );

        let mut malformed = valid;
        malformed.ports[1].cardinality = Some(InputCardinality::OptionalSingle);
        assert_eq!(
            malformed.validate(),
            Err(TypeSystemError::OutputHasInputCardinality("out".into()))
        );
    }

    #[test]
    fn same_dimension_different_units_require_explicit_conversion_block() {
        let source = port("out", PortDirection::Output, ScalarType::F64, Unit::Celsius, None);
        let target = port(
            "in",
            PortDirection::Input,
            ScalarType::F64,
            Unit::Kelvin,
            Some(InputCardinality::RequiredSingle),
        );
        assert_eq!(validate_connection(&source, &target), Ok(()));

        let wrong_dimension = port(
            "in",
            PortDirection::Input,
            ScalarType::F64,
            Unit::Pascal,
            Some(InputCardinality::RequiredSingle),
        );
        assert_eq!(
            validate_connection(&source, &wrong_dimension),
            Err(TypeSystemError::UnitDimensionMismatch {
                source: Unit::Celsius,
                target: Unit::Pascal
            })
        );
    }

    #[test]
    fn connection_rejects_scalar_mismatch_and_reversed_direction() {
        let output = port("out", PortDirection::Output, ScalarType::F32, Unit::None, None);
        let input = port(
            "in",
            PortDirection::Input,
            ScalarType::F64,
            Unit::None,
            Some(InputCardinality::RequiredSingle),
        );
        assert!(matches!(
            validate_connection(&output, &input),
            Err(TypeSystemError::ScalarTypeMismatch { .. })
        ));
        assert_eq!(
            validate_connection(&input, &output),
            Err(TypeSystemError::WrongPortDirection)
        );
    }

    #[test]
    fn unknown_or_unbounded_identifiers_are_rejected() {
        let mut descriptor = BlockTypeDescriptor {
            type_id: "bad type".into(),
            version: 1,
            ports: Vec::new(),
        };
        assert_eq!(descriptor.validate(), Err(TypeSystemError::InvalidTypeId));
        descriptor.type_id = "avic.logic.not".into();
        descriptor.version = 0;
        assert_eq!(descriptor.validate(), Err(TypeSystemError::InvalidVersion));
    }
}

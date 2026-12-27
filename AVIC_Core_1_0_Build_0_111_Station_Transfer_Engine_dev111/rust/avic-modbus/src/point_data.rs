//! Niagara Modbus point data conversion recovered from BModbusClientNumericProxyExt
//! and ModbusResponse bytecode. This module converts wire bytes only; Station
//! status/quality publication and command admission remain in Station Runtime.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum NiagaraDataType {
    Integer = 0,
    Long = 1,
    Float = 2,
    SignedInteger = 3,
    UnsignedLong = 4,
}

impl NiagaraDataType {
    pub const fn from_niagara_ordinal(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Integer),
            1 => Some(Self::Long),
            2 => Some(Self::Float),
            3 => Some(Self::SignedInteger),
            4 => Some(Self::UnsignedLong),
            _ => None,
        }
    }

    pub const fn register_count(self) -> usize {
        match self {
            Self::Integer | Self::SignedInteger => 1,
            Self::Long | Self::Float | Self::UnsignedLong => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointDataError {
    UnsupportedDataType(i32),
    InvalidBitNumber(u8),
    InsufficientData { required: usize, actual: usize },
}

impl core::fmt::Display for PointDataError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnsupportedDataType(v) => write!(f, "unsupported Niagara Modbus data type {v}"),
            Self::InvalidBitNumber(v) => write!(f, "register bit number {v} is outside 0..=15"),
            Self::InsufficientData { required, actual } => {
                write!(f, "Modbus point needs {required} bytes, got {actual}")
            }
        }
    }
}

impl std::error::Error for PointDataError {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NumericValue {
    Signed(i64),
    Unsigned(u64),
    Float(f32),
}

fn word(data: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([data[offset], data[offset + 1]])
}

/// Niagara ModbusResponse.getRegister(offset, 2, long3210, signed).
/// The 3210 order reverses bytes within a 16-bit word.
pub fn decode_register_word(data: &[u8], long_3210_order: bool) -> Result<u16, PointDataError> {
    if data.len() < 2 {
        return Err(PointDataError::InsufficientData { required: 2, actual: data.len() });
    }
    let pair = if long_3210_order { [data[1], data[0]] } else { [data[0], data[1]] };
    Ok(u16::from_be_bytes(pair))
}

/// Niagara 32-bit integer order: 3210 reverses all four bytes; the other
/// legacy order swaps the two 16-bit register words but preserves each word.
pub fn decode_register_dword(data: &[u8], long_3210_order: bool) -> Result<u32, PointDataError> {
    if data.len() < 4 {
        return Err(PointDataError::InsufficientData { required: 4, actual: data.len() });
    }
    let b = if long_3210_order {
        [data[3], data[2], data[1], data[0]]
    } else {
        [data[1], data[0], data[3], data[2]]
    };
    Ok(u32::from_be_bytes(b))
}

/// Float byte ordering follows Niagara ModbusResponse.getFloat(): 3210
/// reverses the four bytes; the alternate mode swaps register words.
pub fn decode_float(data: &[u8], float_3210_order: bool) -> Result<f32, PointDataError> {
    Ok(f32::from_bits(decode_register_dword(data, float_3210_order)?))
}

pub fn decode_numeric(
    data: &[u8],
    data_type: NiagaraDataType,
    float_3210_order: bool,
    long_3210_order: bool,
) -> Result<NumericValue, PointDataError> {
    match data_type {
        NiagaraDataType::Integer => Ok(NumericValue::Unsigned(u64::from(
            decode_register_word(data, long_3210_order)?,
        ))),
        NiagaraDataType::SignedInteger => Ok(NumericValue::Signed(
            i64::from(decode_register_word(data, long_3210_order)? as i16),
        )),
        NiagaraDataType::Long => Ok(NumericValue::Signed(
            i64::from(decode_register_dword(data, long_3210_order)? as i32),
        )),
        NiagaraDataType::UnsignedLong => Ok(NumericValue::Unsigned(u64::from(
            decode_register_dword(data, long_3210_order)?,
        ))),
        NiagaraDataType::Float => Ok(NumericValue::Float(decode_float(data, float_3210_order)?)),
    }
}

/// Niagara RegisterBit point reads one 16-bit register and selects a bit.
pub fn decode_register_bit(
    data: &[u8],
    bit_number: u8,
    long_3210_order: bool,
) -> Result<bool, PointDataError> {
    if bit_number > 15 {
        return Err(PointDataError::InvalidBitNumber(bit_number));
    }
    let value = decode_register_word(data, long_3210_order)?;
    Ok((value & (1u16 << bit_number)) != 0)
}

/// Niagara Boolean point maps a one-byte Modbus status/coil response to bool.
pub fn decode_boolean(data: &[u8], bit_number: u8) -> Result<bool, PointDataError> {
    if bit_number > 7 {
        return Err(PointDataError::InvalidBitNumber(bit_number));
    }
    let Some(value) = data.first() else {
        return Err(PointDataError::InsufficientData { required: 1, actual: 0 });
    };
    Ok((value & (1u8 << bit_number)) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niagara_data_type_ordinals_and_register_spans_match_bytecode() {
        assert_eq!(NiagaraDataType::from_niagara_ordinal(0), Some(NiagaraDataType::Integer));
        assert_eq!(NiagaraDataType::from_niagara_ordinal(4), Some(NiagaraDataType::UnsignedLong));
        assert_eq!(NiagaraDataType::from_niagara_ordinal(5), None);
        assert_eq!(NiagaraDataType::Integer.register_count(), 1);
        assert_eq!(NiagaraDataType::SignedInteger.register_count(), 1);
        assert_eq!(NiagaraDataType::Float.register_count(), 2);
        assert_eq!(NiagaraDataType::Long.register_count(), 2);
    }

    #[test]
    fn integer_signed_and_unsigned_values_follow_niagara_byte_order() {
        assert_eq!(decode_numeric(&[0xff, 0xfe], NiagaraDataType::Integer, false, false).unwrap(),
            NumericValue::Unsigned(65534));
        assert_eq!(decode_numeric(&[0xff, 0xfe], NiagaraDataType::SignedInteger, false, false).unwrap(),
            NumericValue::Signed(-2));
        assert_eq!(decode_numeric(&[0x12, 0x34], NiagaraDataType::Integer, false, true).unwrap(),
            NumericValue::Unsigned(0x3412));
    }

    #[test]
    fn 32_bit_integer_order_matches_niagara_get_register() {
        assert_eq!(decode_register_dword(&[0x12,0x34,0x56,0x78], false).unwrap(), 0x34127856);
        assert_eq!(decode_register_dword(&[0x12,0x34,0x56,0x78], true).unwrap(), 0x78563412);
    }

    #[test]
    fn float_decoding_preserves_ieee754_bits_and_order() {
        let bytes = 1.0f32.to_bits().to_be_bytes();
        assert_eq!(decode_float(&bytes, false).unwrap(), f32::from_bits(0x00003f80));
        assert_eq!(decode_float(&bytes, true).unwrap(), f32::from_bits(0x0000803f));
    }

    #[test]
    fn register_and_status_bits_are_lsb_indexed() {
        assert!(decode_register_bit(&[0x80,0x01], 0, false).unwrap());
        assert!(decode_register_bit(&[0x80,0x01], 15, false).unwrap());
        assert!(decode_boolean(&[0b0000_0100], 2).unwrap());
        assert!(!decode_boolean(&[0b0000_0100], 1).unwrap());
    }

    #[test]
    fn invalid_bit_and_short_data_are_rejected() {
        assert_eq!(decode_register_bit(&[0,1], 16, false), Err(PointDataError::InvalidBitNumber(16)));
        assert_eq!(decode_numeric(&[0], NiagaraDataType::Float, false, false),
            Err(PointDataError::InsufficientData { required: 4, actual: 1 }));
    }
}

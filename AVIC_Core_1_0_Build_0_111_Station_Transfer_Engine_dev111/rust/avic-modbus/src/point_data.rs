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


/// Serializes a Niagara BStatusNumeric value using BModbusClientNumericProxyExt
/// setIntegerByteArray/setLongByteArray/setFloatByteArray bytecode.
///
/// Integer conversion is Java's round-half-away-from-zero followed by saturation.
/// SignedInteger/Long are signed; Integer/UnsignedLong are unsigned.
pub fn encode_numeric(
    value: f64,
    data_type: NiagaraDataType,
    float_3210_order: bool,
    long_3210_order: bool,
) -> Result<Vec<u8>, PointDataError> {
    fn rounded_saturated(value: f64, min: f64, max: f64) -> f64 {
        // Java's dcmpl treats NaN as less than zero; the original branch then
        // subtracts 0.5 and the lower-bound comparison clamps it to min.
        if value.is_nan() {
            return min;
        }
        let rounded = if value < 0.0 { value - 0.5 } else { value + 0.5 };
        if rounded > max { max } else if rounded < min { min } else { rounded }
    }

    fn ordered_dword(value: u32, reverse_3210: bool) -> Vec<u8> {
        let b = value.to_be_bytes();
        if reverse_3210 {
            vec![b[0], b[1], b[2], b[3]]
        } else {
            vec![b[2], b[3], b[0], b[1]]
        }
    }

    match data_type {
        NiagaraDataType::Integer | NiagaraDataType::SignedInteger => {
            let (min, max) = if data_type == NiagaraDataType::SignedInteger {
                (-32768.0, 32767.0)
            } else {
                (0.0, 65535.0)
            };
            let integer = rounded_saturated(value, min, max) as i32;
            Ok((integer as u16).to_be_bytes().to_vec())
        }
        NiagaraDataType::Long | NiagaraDataType::UnsignedLong => {
            let (min, max) = if data_type == NiagaraDataType::Long {
                (-2_147_483_648.0, 2_147_483_647.0)
            } else {
                (0.0, 4_294_967_295.0)
            };
            let integer = rounded_saturated(value, min, max) as i64 as u32;
            Ok(ordered_dword(integer, long_3210_order))
        }
        NiagaraDataType::Float => {
            let float = value as f32;
            // java.lang.Float.floatToIntBits canonicalizes every NaN payload.
            let bits = if float.is_nan() { 0x7fc0_0000 } else { float.to_bits() };
            Ok(ordered_dword(bits, float_3210_order))
        }
    }
}

/// Niagara RegisterBit writable behavior: read the containing register, change
/// exactly one LSB-indexed bit, then write the full 16-bit register back.
/// The caller performs the read before this pure transformation.
pub fn update_register_bit(
    current_register: u16,
    bit_number: u8,
    value: bool,
) -> Result<u16, PointDataError> {
    if bit_number > 15 {
        return Err(PointDataError::InvalidBitNumber(bit_number));
    }
    let mask = 1u16 << bit_number;
    Ok(if value { current_register | mask } else { current_register & !mask })
}

/// Niagara RegisterBit write selects FC06 by default, or FC16 when the device's
/// preset-multiple option is enabled. It always writes exactly one register.
pub const fn register_bit_write_function(preset_multiple: bool) -> u8 {
    if preset_multiple { 16 } else { 6 }
}


/// Niagara BModbusStringRecord.getStringBytes(): allocate exactly two bytes
/// per register, copy input bytes, then repeat the configured pad byte.
/// Java uses the platform default charset; this API intentionally accepts
/// already encoded bytes so the host can select the same charset explicitly.
pub fn encode_string_bytes(input: &[u8], number_registers: usize, pad: Option<u8>) -> Vec<u8> {
    let mut output = vec![pad.unwrap_or(0); number_registers.saturating_mul(2)];
    let count = input.len().min(output.len());
    output[..count].copy_from_slice(&input[..count]);
    output
}

/// Niagara BModbusStringRecord.padBytes(): identical fixed-width padding,
/// but input is an already decoded byte array from the record.
pub fn pad_string_bytes(input: &[u8], number_registers: usize, pad: Option<u8>) -> Vec<u8> {
    encode_string_bytes(input, number_registers, pad)
}

/// Extract a numeric bit field exactly as NumericBitsProxyExt.getBitsValue:
/// (register & mask) arithmetic-shifted by beginningBit.
pub fn extract_numeric_bits(register: i32, beginning_bit: u8, number_of_bits: u8) -> Result<i32, PointDataError> {
    let mask = numeric_bits_mask(beginning_bit, number_of_bits)?;
    Ok((register & mask) >> beginning_bit)
}

/// Niagara checkBitFieldSize clamps an invalid bit-field width to the
/// available bits in a 16-bit register. Valid bit positions are 0..15.
pub fn numeric_bits_mask(beginning_bit: u8, number_of_bits: u8) -> Result<i32, PointDataError> {
    if beginning_bit > 15 || number_of_bits == 0 || number_of_bits > 16
        || u16::from(beginning_bit) + u16::from(number_of_bits) > 16 {
        return Err(PointDataError::InvalidBitNumber(beginning_bit));
    }
    let low_mask = if number_of_bits == 16 { 0xffffu32 } else { (1u32 << number_of_bits) - 1 };
    Ok((low_mask << beginning_bit) as i32)
}

/// Niagara checkBitFieldSize() behavior: if beginningBit + numberOfBits
/// exceeds 16, log/configuration code clamps numberOfBits to 16-beginningBit.
pub fn normalize_numeric_bits_width(beginning_bit: u8, number_of_bits: u8) -> Result<u8, PointDataError> {
    if beginning_bit > 15 || number_of_bits == 0 {
        return Err(PointDataError::InvalidBitNumber(beginning_bit));
    }
    let available = 16 - beginning_bit;
    Ok(number_of_bits.min(available))
}

/// EnumBits rejects ordinals larger than the field mask before issuing IO.
pub fn validate_enum_ordinal(ordinal: i32, number_of_bits: u8) -> Result<(), PointDataError> {
    if number_of_bits == 0 || number_of_bits > 16 {
        return Err(PointDataError::InvalidBitNumber(number_of_bits));
    }
    let max = if number_of_bits == 16 { 65535 } else { (1i32 << number_of_bits) - 1 };
    if ordinal < 0 || ordinal > max {
        return Err(PointDataError::InvalidBitNumber(number_of_bits));
    }
    Ok(())
}

/// Merge a value into a bit field, preserving every bit outside its mask.
/// The caller supplies the current parent point output as Niagara does.
pub fn merge_numeric_bits(current_register: i32, value: i32, beginning_bit: u8, number_of_bits: u8) -> Result<i32, PointDataError> {
    let mask = numeric_bits_mask(beginning_bit, number_of_bits)?;
    Ok((current_register & !mask) | ((value << beginning_bit) & mask))
}

/// EnumBits uses the same register mask and offset, but the inserted value is
/// the enum ordinal; Niagara stores the resulting register value as float.
pub fn merge_enum_bits(current_register: i32, ordinal: i32, beginning_bit: u8, number_of_bits: u8) -> Result<i32, PointDataError> {
    merge_numeric_bits(current_register, ordinal, beginning_bit, number_of_bits)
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
    fn thirty_two_bit_integer_order_matches_niagara_get_register() {
        assert_eq!(decode_register_dword(&[0x12,0x34,0x56,0x78], false).unwrap(), 0x34127856);
        assert_eq!(decode_register_dword(&[0x12,0x34,0x56,0x78], true).unwrap(), 0x78563412);
    }

    #[test]
    fn float_decoding_preserves_ieee754_bits_and_order() {
        let bytes = 1.0f32.to_bits().to_be_bytes();
        assert_eq!(decode_float(&bytes, false).unwrap(), f32::from_bits(0x803f0000));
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
    #[test]
    fn numeric_write_rounding_clamping_and_signedness_match_niagara_bytecode() {
        assert_eq!(encode_numeric(1.5, NiagaraDataType::Integer, false, false).unwrap(), [0, 2]);
        assert_eq!(encode_numeric(-1.5, NiagaraDataType::SignedInteger, false, false).unwrap(), [0xff, 0xfe]);
        assert_eq!(encode_numeric(70000.0, NiagaraDataType::Integer, false, false).unwrap(), [0xff, 0xff]);
        assert_eq!(encode_numeric(-70000.0, NiagaraDataType::SignedInteger, false, false).unwrap(), [0x80, 0]);
        assert_eq!(encode_numeric(f64::NAN, NiagaraDataType::Integer, false, false).unwrap(), [0, 0]);
    }

    #[test]
    fn long_and_float_write_byte_orders_match_niagara_bytecode() {
        assert_eq!(encode_numeric(0x12345678 as f64, NiagaraDataType::Long, false, false).unwrap(),
            [0x56, 0x78, 0x12, 0x34]);
        assert_eq!(encode_numeric(0x12345678 as f64, NiagaraDataType::Long, false, true).unwrap(),
            [0x12, 0x34, 0x56, 0x78]);
        assert_eq!(encode_numeric(1.0, NiagaraDataType::Float, false, false).unwrap(),
            [0, 0, 0x3f, 0x80]);
        assert_eq!(encode_numeric(1.0, NiagaraDataType::Float, true, false).unwrap(),
            [0x3f, 0x80, 0, 0]);
    }

    #[test]
    fn writable_register_bit_is_read_modify_write_not_single_bit_coil() {
        assert_eq!(update_register_bit(0x8001, 1, true).unwrap(), 0x8003);
        assert_eq!(update_register_bit(0x8003, 1, false).unwrap(), 0x8001);
        assert_eq!(register_bit_write_function(false), 6);
        assert_eq!(register_bit_write_function(true), 16);
    }

    #[test]
    fn fixed_width_string_encoding_truncates_and_pads_like_niagara() {
        assert_eq!(encode_string_bytes(b"ABCD", 2, None), b"ABCD");
        assert_eq!(encode_string_bytes(b"ABCDE", 2, None), b"ABCD");
        assert_eq!(encode_string_bytes(b"AB", 3, Some(b' ')), b"AB  ");
        assert_eq!(encode_string_bytes(b"", 2, None), [0, 0, 0, 0]);
    }

    #[test]
    fn numeric_and_enum_bitfields_preserve_unselected_bits() {
        assert_eq!(numeric_bits_mask(4, 3).unwrap(), 0x70);
        assert_eq!(extract_numeric_bits(0b1011_0000, 4, 3).unwrap(), 3);
        assert_eq!(merge_numeric_bits(0xa50f, 2, 4, 3).unwrap(), 0xa52f);
        assert_eq!(merge_enum_bits(0xa50f, 5, 4, 3).unwrap(), 0xa55f);
        assert!(numeric_bits_mask(15, 2).is_err());
    }

    #[test]
    fn bitfield_width_clamp_and_enum_ordinal_validation_match_niagara() {
        assert_eq!(normalize_numeric_bits_width(12, 8).unwrap(), 4);
        assert_eq!(normalize_numeric_bits_width(0, 16).unwrap(), 16);
        assert!(validate_enum_ordinal(7, 3).is_ok());
        assert!(validate_enum_ordinal(8, 3).is_err());
        assert!(validate_enum_ordinal(0, 0).is_err());
    }



/// Exact BModbusStringRecord padding: Java repeats the complete encoded pad
/// byte sequence, not merely its first byte. None means NUL padding; an empty
/// Some slice leaves the zero-initialized remainder unchanged.
pub fn encode_string_record_bytes(
    input: &[u8],
    number_registers: usize,
    pad: Option<&[u8]>,
) -> Vec<u8> {
    let capacity = number_registers.saturating_mul(2);
    let mut output = vec![0u8; capacity];
    let copied = input.len().min(capacity);
    output[..copied].copy_from_slice(&input[..copied]);
    if copied == capacity { return output; }
    let pattern = pad.unwrap_or(&[0u8]);
    if pattern.is_empty() { return output; }
    for (index, slot) in output[copied..].iter_mut().enumerate() {
        *slot = pattern[index % pattern.len()];
    }
    output
}

/// Niagara ModbusResponse.getString(n) compares n (register count) to the
/// response byteCount, then returns exactly byteCount bytes without trimming.
pub fn decode_string_response(data: &[u8], byte_count: usize, number_registers: usize) -> Result<Vec<u8>, PointDataError> {
    if number_registers > byte_count {
        return Err(PointDataError::InsufficientData { required: number_registers, actual: byte_count });
    }
    if byte_count > data.len() {
        return Err(PointDataError::InsufficientData { required: byte_count, actual: data.len() });
    }
    Ok(data[..byte_count].to_vec())
}

/// The server-side BModbusStringRecord display value uses String.trim(); keep
/// this presentation conversion separate from the exact persisted byte blob.
pub fn trim_string_record_display(input: &str) -> &str { input.trim() }

//! Lossless BACnet application-tag decoder used by Station-owned service managers.
//!
//! The C Worker frames CreateObject APDUs and returns each Initial Value's
//! complete encoded value. Rust decodes the application tags before a typed
//! Niagara Creator is allowed to validate or mutate the Station model.

#[derive(Clone, Debug, PartialEq)]
pub enum BacnetApplicationValue {
    Null,
    Boolean(bool),
    Unsigned(u64),
    Signed(i64),
    Real(f32),
    Double(f64),
    OctetString(Vec<u8>),
    CharacterString { encoding: u8, bytes: Vec<u8> },
    BitString { unused_bits: u8, bytes: Vec<u8> },
    Enumerated(u32),
    Date([u8; 4]),
    Time([u8; 4]),
    ObjectIdentifier { object_type: u16, instance: u32 },
    ContextPrimitive { tag_number: u32, bytes: Vec<u8> },
    OpeningTag(u32),
    ClosingTag(u32),
    UnsupportedApplication { tag_number: u32, bytes: Vec<u8> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetApplicationValueDecodeError {
    EmptyInput,
    InvalidHex,
    TruncatedTag,
    TruncatedLength,
    InvalidLength,
    InvalidBoolean,
    InvalidNull,
    InvalidInteger,
    InvalidReal,
    InvalidDouble,
    InvalidCharacterString,
    InvalidBitString,
    InvalidDate,
    InvalidTime,
    InvalidObjectIdentifier,
    TooManyValues,
}

pub const MAX_APPLICATION_VALUE_BYTES: usize = 8192;
const MAX_APPLICATION_VALUES: usize = 256;

fn decode_length(
    bytes: &[u8],
    offset: &mut usize,
    lvt: u8,
) -> Result<usize, BacnetApplicationValueDecodeError> {
    match lvt {
        0..=4 => Ok(usize::from(lvt)),
        5 => {
            let first = *bytes
                .get(*offset)
                .ok_or(BacnetApplicationValueDecodeError::TruncatedLength)?;
            *offset += 1;
            match first {
                0..=253 => Ok(usize::from(first)),
                254 => {
                    let end = offset
                        .checked_add(2)
                        .ok_or(BacnetApplicationValueDecodeError::InvalidLength)?;
                    let raw = bytes
                        .get(*offset..end)
                        .ok_or(BacnetApplicationValueDecodeError::TruncatedLength)?;
                    *offset = end;
                    Ok(usize::from(u16::from_be_bytes([raw[0], raw[1]])))
                }
                255 => {
                    let end = offset
                        .checked_add(4)
                        .ok_or(BacnetApplicationValueDecodeError::InvalidLength)?;
                    let raw = bytes
                        .get(*offset..end)
                        .ok_or(BacnetApplicationValueDecodeError::TruncatedLength)?;
                    *offset = end;
                    usize::try_from(u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
                        .map_err(|_| BacnetApplicationValueDecodeError::InvalidLength)
                }
            }
        }
        _ => Err(BacnetApplicationValueDecodeError::InvalidLength),
    }
}

fn decode_unsigned(bytes: &[u8]) -> Result<u64, BacnetApplicationValueDecodeError> {
    if bytes.is_empty() || bytes.len() > 8 {
        return Err(BacnetApplicationValueDecodeError::InvalidInteger);
    }
    let mut value = 0u64;
    for byte in bytes {
        value = (value << 8) | u64::from(*byte);
    }
    Ok(value)
}

fn decode_signed(bytes: &[u8]) -> Result<i64, BacnetApplicationValueDecodeError> {
    if bytes.is_empty() || bytes.len() > 8 {
        return Err(BacnetApplicationValueDecodeError::InvalidInteger);
    }
    let mut value = 0u64;
    for byte in bytes {
        value = (value << 8) | u64::from(*byte);
    }
    if bytes[0] & 0x80 != 0 && bytes.len() < 8 {
        value |= u64::MAX << (bytes.len() * 8);
    }
    Ok(i64::from_be_bytes(value.to_be_bytes()))
}

fn decode_one(
    bytes: &[u8],
    offset: usize,
    property_state_boolean: bool,
) -> Result<(BacnetApplicationValue, usize), BacnetApplicationValueDecodeError> {
    let first = *bytes
        .get(offset)
        .ok_or(BacnetApplicationValueDecodeError::TruncatedTag)?;
    let mut cursor = offset + 1;
    let mut tag_number = u32::from(first >> 4);
    if tag_number == 15 {
        tag_number = u32::from(
            *bytes
                .get(cursor)
                .ok_or(BacnetApplicationValueDecodeError::TruncatedTag)?,
        );
        cursor += 1;
    }
    let context = first & 0x08 != 0;
    let lvt = first & 0x07;

    if context && lvt == 6 {
        return Ok((
            BacnetApplicationValue::OpeningTag(tag_number),
            cursor - offset,
        ));
    }
    if context && lvt == 7 {
        return Ok((
            BacnetApplicationValue::ClosingTag(tag_number),
            cursor - offset,
        ));
    }
    // In BACnet Event_Parameter ChangeOfState, PropertyStates is a
    // CHOICE list nested at [1][1]. Its Boolean alternative (choice 0) stores
    // the value in LVT rather than a length-prefixed payload. The outer [1]
    // may first contain Time_Delay [0] as an ordinary unsigned value; do not
    // apply the Boolean rule until the inner PropertyStates [1] is open.
    if context && property_state_boolean && tag_number == 0 && lvt <= 1 {
        return Ok((
            BacnetApplicationValue::ContextPrimitive {
                tag_number,
                bytes: vec![lvt],
            },
            cursor - offset,
        ));
    }

    if !context && tag_number == 1 {
        return match lvt {
            0 => Ok((BacnetApplicationValue::Boolean(false), cursor - offset)),
            1 => Ok((BacnetApplicationValue::Boolean(true), cursor - offset)),
            _ => Err(BacnetApplicationValueDecodeError::InvalidBoolean),
        };
    }

    let length = decode_length(bytes, &mut cursor, lvt)?;
    let end = cursor
        .checked_add(length)
        .ok_or(BacnetApplicationValueDecodeError::InvalidLength)?;
    let payload = bytes
        .get(cursor..end)
        .ok_or(BacnetApplicationValueDecodeError::TruncatedLength)?;
    let consumed = end - offset;

    if context {
        return Ok((
            BacnetApplicationValue::ContextPrimitive {
                tag_number,
                bytes: payload.to_vec(),
            },
            consumed,
        ));
    }

    let value = match tag_number {
        0 if payload.is_empty() => BacnetApplicationValue::Null,
        0 => return Err(BacnetApplicationValueDecodeError::InvalidNull),
        2 => BacnetApplicationValue::Unsigned(decode_unsigned(payload)?),
        3 => BacnetApplicationValue::Signed(decode_signed(payload)?),
        4 if payload.len() == 4 => {
            BacnetApplicationValue::Real(f32::from_bits(u32::from_be_bytes([
                payload[0], payload[1], payload[2], payload[3],
            ])))
        }
        4 => return Err(BacnetApplicationValueDecodeError::InvalidReal),
        5 if payload.len() == 8 => {
            BacnetApplicationValue::Double(f64::from_bits(u64::from_be_bytes([
                payload[0], payload[1], payload[2], payload[3], payload[4], payload[5], payload[6],
                payload[7],
            ])))
        }
        5 => return Err(BacnetApplicationValueDecodeError::InvalidDouble),
        6 => BacnetApplicationValue::OctetString(payload.to_vec()),
        7 if !payload.is_empty() => BacnetApplicationValue::CharacterString {
            encoding: payload[0],
            bytes: payload[1..].to_vec(),
        },
        7 => return Err(BacnetApplicationValueDecodeError::InvalidCharacterString),
        8 if !payload.is_empty() && payload[0] <= 7 => {
            let unused_bits = payload[0];
            let data = &payload[1..];
            if data.is_empty() && unused_bits != 0 {
                return Err(BacnetApplicationValueDecodeError::InvalidBitString);
            }
            if data
                .last()
                .is_some_and(|last| unused_bits != 0 && (last & ((1u8 << unused_bits) - 1)) != 0)
            {
                return Err(BacnetApplicationValueDecodeError::InvalidBitString);
            }
            BacnetApplicationValue::BitString {
                unused_bits,
                bytes: data.to_vec(),
            }
        }
        8 => return Err(BacnetApplicationValueDecodeError::InvalidBitString),
        9 => BacnetApplicationValue::Enumerated(
            u32::try_from(decode_unsigned(payload)?)
                .map_err(|_| BacnetApplicationValueDecodeError::InvalidInteger)?,
        ),
        10 if payload.len() == 4 => {
            BacnetApplicationValue::Date([payload[0], payload[1], payload[2], payload[3]])
        }
        10 => return Err(BacnetApplicationValueDecodeError::InvalidDate),
        11 if payload.len() == 4 => {
            BacnetApplicationValue::Time([payload[0], payload[1], payload[2], payload[3]])
        }
        11 => return Err(BacnetApplicationValueDecodeError::InvalidTime),
        12 if payload.len() == 4 => {
            let encoded = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
            BacnetApplicationValue::ObjectIdentifier {
                object_type: (encoded >> 22) as u16,
                instance: encoded & 0x003f_ffff,
            }
        }
        12 => return Err(BacnetApplicationValueDecodeError::InvalidObjectIdentifier),
        _ => BacnetApplicationValue::UnsupportedApplication {
            tag_number,
            bytes: payload.to_vec(),
        },
    };
    Ok((value, consumed))
}

/// Decode one or more complete BACnet application/context-tag values.
///
/// Context tags are retained rather than interpreted as application values;
/// the registered object Creator remains responsible for property semantics.
pub fn decode_application_values(
    bytes: &[u8],
) -> Result<Vec<BacnetApplicationValue>, BacnetApplicationValueDecodeError> {
    decode_application_values_with_limits(
        bytes,
        MAX_APPLICATION_VALUE_BYTES,
        MAX_APPLICATION_VALUES,
    )
}

/// Decode with explicit bounds for large constructed BACnet properties.
/// Schedule Weekly_Schedule can contain more than 256 individual tags and
/// uses a larger property buffer than scalar CreateObject initial values.
pub fn decode_application_values_with_limits(
    bytes: &[u8],
    max_bytes: usize,
    max_values: usize,
) -> Result<Vec<BacnetApplicationValue>, BacnetApplicationValueDecodeError> {
    if bytes.is_empty() {
        return Err(BacnetApplicationValueDecodeError::EmptyInput);
    }
    if max_values == 0 || bytes.len() > max_bytes {
        return Err(BacnetApplicationValueDecodeError::InvalidLength);
    }
    let mut values = Vec::new();
    let mut constructed_tags = Vec::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        if values.len() >= max_values {
            return Err(BacnetApplicationValueDecodeError::TooManyValues);
        }
        let property_state_boolean =
            constructed_tags.len() == 2 && constructed_tags[0] == 1 && constructed_tags[1] == 1;
        let (value, consumed) = decode_one(bytes, offset, property_state_boolean)?;
        if consumed == 0 {
            return Err(BacnetApplicationValueDecodeError::InvalidLength);
        }
        match &value {
            BacnetApplicationValue::OpeningTag(tag) => constructed_tags.push(*tag),
            BacnetApplicationValue::ClosingTag(tag) if constructed_tags.last() == Some(tag) => {
                constructed_tags.pop();
            }
            _ => {}
        }
        values.push(value);
        offset = offset
            .checked_add(consumed)
            .ok_or(BacnetApplicationValueDecodeError::InvalidLength)?;
    }
    if !constructed_tags.is_empty() {
        return Err(BacnetApplicationValueDecodeError::InvalidLength);
    }
    Ok(values)
}

/// Decode a hexadecimal wire value produced by the C BACnet stack adapter.
pub fn decode_application_values_hex(
    hex: &str,
) -> Result<Vec<BacnetApplicationValue>, BacnetApplicationValueDecodeError> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) || hex.len() > MAX_APPLICATION_VALUE_BYTES * 2
    {
        return Err(BacnetApplicationValueDecodeError::InvalidHex);
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let digit = |value: u8| -> Option<u8> {
            match value {
                b'0'..=b'9' => Some(value - b'0'),
                b'a'..=b'f' => Some(value - b'a' + 10),
                b'A'..=b'F' => Some(value - b'A' + 10),
                _ => None,
            }
        };
        let high = digit(pair[0]).ok_or(BacnetApplicationValueDecodeError::InvalidHex)?;
        let low = digit(pair[1]).ok_or(BacnetApplicationValueDecodeError::InvalidHex)?;
        bytes.push((high << 4) | low);
    }
    decode_application_values(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_decoder_accepts_full_binary_payload_limit() {
        // BACnet extended-length OCTET STRING: 4-byte header + 8188-byte payload.
        let mut encoded = vec![0x65, 0xFE, 0x1F, 0xFC];
        encoded.resize(MAX_APPLICATION_VALUE_BYTES, 0);
        let hex = encoded
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let decoded = decode_application_values_hex(&hex).unwrap();
        assert_eq!(
            decoded,
            vec![BacnetApplicationValue::OctetString(vec![
                0;
                MAX_APPLICATION_VALUE_BYTES
                    - 4
            ])]
        );
        assert_eq!(
            decode_application_values_hex(&(hex + "00")),
            Err(BacnetApplicationValueDecodeError::InvalidHex)
        );
    }

    #[test]
    fn decodes_basic_application_values() {
        assert_eq!(
            decode_application_values_hex("10").unwrap(),
            vec![BacnetApplicationValue::Boolean(false)]
        );
        assert_eq!(
            decode_application_values_hex("11").unwrap(),
            vec![BacnetApplicationValue::Boolean(true)]
        );
        assert_eq!(
            decode_application_values_hex("2107").unwrap(),
            vec![BacnetApplicationValue::Unsigned(7)]
        );
        assert_eq!(
            decode_application_values_hex("31ff").unwrap(),
            vec![BacnetApplicationValue::Signed(-1)]
        );
        assert_eq!(
            decode_application_values_hex("4400000000").unwrap(),
            vec![BacnetApplicationValue::Real(0.0)]
        );
    }

    #[test]
    fn decodes_niagara_change_of_state_context_boolean_using_lvt_without_consuming_next_tag() {
        assert_eq!(
            decode_application_values_hex("1e091e1e0919021f1f").unwrap(),
            vec![
                BacnetApplicationValue::OpeningTag(1),
                BacnetApplicationValue::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![30],
                },
                BacnetApplicationValue::OpeningTag(1),
                BacnetApplicationValue::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![1],
                },
                BacnetApplicationValue::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![2],
                },
                BacnetApplicationValue::ClosingTag(1),
                BacnetApplicationValue::ClosingTag(1),
            ]
        );
        assert_eq!(
            decode_application_values_hex("1e091e1e081f1f").unwrap(),
            vec![
                BacnetApplicationValue::OpeningTag(1),
                BacnetApplicationValue::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![30],
                },
                BacnetApplicationValue::OpeningTag(1),
                BacnetApplicationValue::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![0],
                },
                BacnetApplicationValue::ClosingTag(1),
                BacnetApplicationValue::ClosingTag(1),
            ]
        );
    }

    #[test]
    fn decodes_object_identifier_and_context_tags_without_losing_bytes() {
        assert_eq!(
            decode_application_values_hex("c402000001").unwrap(),
            vec![BacnetApplicationValue::ObjectIdentifier {
                object_type: 8,
                instance: 1,
            }]
        );
        assert_eq!(
            decode_application_values_hex("1e").unwrap(),
            vec![BacnetApplicationValue::OpeningTag(1)]
        );
        assert_eq!(
            decode_application_values_hex("1f").unwrap(),
            vec![BacnetApplicationValue::ClosingTag(1)]
        );
        assert_eq!(
            decode_application_values_hex("2901").unwrap(),
            vec![BacnetApplicationValue::ContextPrimitive {
                tag_number: 2,
                bytes: vec![1],
            }]
        );
    }

    #[test]
    fn rejects_truncated_and_malformed_application_values() {
        assert_eq!(
            decode_application_values_hex("25"),
            Err(BacnetApplicationValueDecodeError::TruncatedLength)
        );
        assert_eq!(
            decode_application_values_hex("12"),
            Err(BacnetApplicationValueDecodeError::InvalidBoolean)
        );
        assert_eq!(
            decode_application_values_hex(""),
            Err(BacnetApplicationValueDecodeError::InvalidHex)
        );
        // Context tag 4 is not an application REAL. Preserve its bytes
        // for the registered object Creator to interpret by property.
        assert_eq!(
            decode_application_values_hex("4a0000").unwrap(),
            vec![BacnetApplicationValue::ContextPrimitive {
                tag_number: 4,
                bytes: vec![0, 0],
            }]
        );
        assert_eq!(
            decode_application_values_hex("420000"),
            Err(BacnetApplicationValueDecodeError::InvalidReal)
        );
    }
}

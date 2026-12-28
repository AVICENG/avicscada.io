//! Niagara Creator-specific CreateObject initial-value decoders.
//!
//! The APDU/Worker supplies each property as an independent encoded BACnet
//! value. This module converts those values into the concrete Station manager
//! descriptors; Station component bindings and folder identities are injected
//! by the trusted manager and are never accepted from the BACnet peer.

use crate::bacnet_application_value::{decode_application_values, BacnetApplicationValue as Value};
use crate::bacnet_creator_decode::{
    decode_creator_initial_properties, BacnetCreatorDecodeError, BacnetCreatorNode,
};
use crate::bacnet_server_calendar::{BacnetCalendarDate, BacnetCalendarEntry};
use crate::bacnet_server_contract::{
    BacnetObjectId, BacnetServerComponentBinding, BacnetServerDevice,
};
use crate::bacnet_server_events::{
    BacnetEventBitStringValue, BacnetEventCharacterStringValue,
    BacnetEventDeviceObjectPropertyReference, BacnetEventEnrollmentDescriptor,
    BacnetEventParameters, BacnetEventPropertyReference, BacnetEventPropertyState,
    BacnetEventPropertyStateValue, BacnetEventType, BacnetNotificationClassDescriptor,
    BacnetNotificationRecipient, BacnetNotifyType,
};
use crate::bacnet_server_object_lifecycle::{
    create_event_enrollment_object_at_instance, create_notification_class_object_at_instance,
    create_schedule_object_at_instance, create_trend_log_object_at_instance,
    creator_property_contract, BacnetCalendarCreateSpec, BacnetObjectLifecycleError,
    BacnetObjectLifecyclePolicy, BacnetScheduleCreateSpec, BacnetStationObjectCreatePlan,
};
use crate::bacnet_server_resources::{
    BacnetHistoryBinding, BacnetHistoryExportDescriptor, BacnetHistoryRecordMode,
    BacnetScheduleDataType, BacnetTrendLogKind,
};
use crate::bacnet_server_schedule::{
    infer_niagara_schedule_value_type_with_reference_lookup, BacnetScheduleProgram,
    BacnetScheduleTime, BacnetScheduleWireDailyProgram, BacnetScheduleWireException,
    BacnetScheduleWireProgram, BacnetScheduleWireTimeValue, BacnetScheduleWireWeeklyProgram,
    ScheduleDailyProgram, ScheduleDate, ScheduleDateRange, ScheduleException,
    ScheduleExceptionDate, ScheduleObjectPropertyReference, ScheduleValue, ScheduleValueType,
};
use crate::bacnet_trend_log_records::TrendLogMultipleReference;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetCreatorInitialValueError {
    UnsupportedCreator,
    InvalidObjectIdentifier,
    InvalidPropertySet,
    InvalidPropertyValue,
    InvalidCharacterEncoding,
    InvalidObjectPropertyReference,
    UnsupportedEventType,
    UnsupportedEventParameter,
    InvalidEventDescriptor,
    Decode(BacnetCreatorDecodeError),
    Lifecycle(BacnetObjectLifecycleError),
}

impl From<BacnetCreatorDecodeError> for BacnetCreatorInitialValueError {
    fn from(value: BacnetCreatorDecodeError) -> Self {
        Self::Decode(value)
    }
}

impl From<BacnetObjectLifecycleError> for BacnetCreatorInitialValueError {
    fn from(value: BacnetObjectLifecycleError) -> Self {
        Self::Lifecycle(value)
    }
}

fn property_values(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<Option<Vec<Value>>, BacnetCreatorInitialValueError> {
    let Some((_, bytes)) = encoded.iter().find(|(id, _)| *id == property_id) else {
        return Ok(None);
    };
    decode_application_values(bytes)
        .map(Some)
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)
}

fn primitive_u32(node: &BacnetCreatorNode) -> Option<u32> {
    match node {
        BacnetCreatorNode::Value(Value::Unsigned(value)) => u32::try_from(*value).ok(),
        BacnetCreatorNode::Value(Value::Enumerated(value)) => Some(*value),
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) => decode_unsigned(bytes),
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => {
            primitive_u32(&children[0])
        }
        _ => None,
    }
}

fn decode_unsigned(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    Some(
        bytes
            .iter()
            .fold(0u32, |value, byte| (value << 8) | u32::from(*byte)),
    )
}

fn property_u32(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<Option<u32>, BacnetCreatorInitialValueError> {
    let Some(values) = property_values(encoded, property_id)? else {
        return Ok(None);
    };
    if values.len() != 1 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    let value = match &values[0] {
        Value::Unsigned(value) => u32::try_from(*value).ok(),
        Value::Enumerated(value) => Some(*value),
        _ => None,
    }
    .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(Some(value))
}

fn property_bool(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<Option<bool>, BacnetCreatorInitialValueError> {
    let Some(values) = property_values(encoded, property_id)? else {
        return Ok(None);
    };
    if values.len() != 1 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    match &values[0] {
        Value::Boolean(value) => Ok(Some(*value)),
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn property_string(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<Option<String>, BacnetCreatorInitialValueError> {
    let Some(values) = property_values(encoded, property_id)? else {
        return Ok(None);
    };
    if values.len() != 1 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    match &values[0] {
        Value::CharacterString { encoding, bytes } => {
            decode_bacnet_character_string(*encoding, bytes).map(Some)
        }
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn decode_bacnet_character_string(
    encoding: u8,
    bytes: &[u8],
) -> Result<String, BacnetCreatorInitialValueError> {
    match encoding {
        0 if bytes.iter().all(|byte| *byte < 0x80) => String::from_utf8(bytes.to_vec())
            .map_err(|_| BacnetCreatorInitialValueError::InvalidCharacterEncoding),
        5 => Ok(bytes.iter().map(|byte| char::from(*byte)).collect()),
        4 if bytes.len() % 2 == 0 => {
            let units = bytes
                .chunks_exact(2)
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>();
            String::from_utf16(&units)
                .map_err(|_| BacnetCreatorInitialValueError::InvalidCharacterEncoding)
        }
        3 if bytes.len() % 4 == 0 => {
            let mut output = String::new();
            for chunk in bytes.chunks_exact(4) {
                let codepoint = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                output.push(
                    char::from_u32(codepoint)
                        .ok_or(BacnetCreatorInitialValueError::InvalidCharacterEncoding)?,
                );
            }
            Ok(output)
        }
        _ => Err(BacnetCreatorInitialValueError::InvalidCharacterEncoding),
    }
}

fn property_bitmask(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<Option<u8>, BacnetCreatorInitialValueError> {
    let Some(values) = property_values(encoded, property_id)? else {
        return Ok(None);
    };
    if values.len() != 1 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    match &values[0] {
        Value::BitString { unused_bits, bytes } if *unused_bits == 5 && bytes.len() == 1 => {
            let mask = bytes.first().copied().unwrap_or(0);
            if mask & 0x1f != 0 {
                return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
            }
            Ok(Some(mask >> 5))
        }
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn find_context(node: &BacnetCreatorNode, tag: u32) -> Option<&BacnetCreatorNode> {
    let BacnetCreatorNode::Constructed { children, .. } = node else {
        return None;
    };
    children.iter().find(|child| match child {
        BacnetCreatorNode::Constructed { tag_number, .. } => *tag_number == tag,
        BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, .. }) => *tag_number == tag,
        _ => false,
    })
}

fn node_unsigned(node: &BacnetCreatorNode) -> Option<u32> {
    primitive_u32(node)
}

fn node_bool(node: &BacnetCreatorNode) -> Option<bool> {
    match node {
        BacnetCreatorNode::Value(Value::Boolean(value)) => Some(*value),
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 1 => {
            match bytes[0] {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            }
        }
        _ => None,
    }
}

fn node_real(node: &BacnetCreatorNode) -> Option<f64> {
    match node {
        BacnetCreatorNode::Value(Value::Real(value)) => Some(f64::from(*value)),
        BacnetCreatorNode::Value(Value::Double(value)) if value.is_finite() => Some(*value),
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 => {
            Some(f64::from(f32::from_be_bytes(
                bytes.as_slice().try_into().ok()?,
            )))
        }
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 8 => {
            Some(f64::from_be_bytes(bytes.as_slice().try_into().ok()?))
        }
        _ => None,
    }
    .filter(|value| value.is_finite())
}

fn collect_context_primitives(node: &BacnetCreatorNode, output: &mut Vec<(u32, Vec<u8>)>) {
    match node {
        BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, bytes }) => {
            output.push((*tag_number, bytes.clone()))
        }
        BacnetCreatorNode::Constructed { children, .. } => {
            for child in children {
                collect_context_primitives(child, output);
            }
        }
        _ => {}
    }
}

fn decode_object_property_reference(
    node: &BacnetCreatorNode,
) -> Result<BacnetEventDeviceObjectPropertyReference, BacnetCreatorInitialValueError> {
    let mut fields = Vec::new();
    collect_context_primitives(node, &mut fields);
    let mut object = None;
    let mut property = None;
    let mut array_index = None;
    let mut device_instance = None;
    let mut object_count = 0usize;
    let mut property_count = 0usize;
    let mut array_count = 0usize;
    let mut device_count = 0usize;
    for (tag, bytes) in fields {
        match tag {
            0 => {
                if bytes.len() != 4 {
                    return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
                }
                object_count += 1;
                let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                object = Some(BacnetObjectId {
                    object_type: (id >> 22) as u16,
                    instance: id & 0x003f_ffff,
                });
            }
            1 => {
                property_count += 1;
                property = decode_unsigned(&bytes);
            }
            2 => {
                array_count += 1;
                array_index = Some(
                    decode_unsigned(&bytes)
                        .ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
                );
            }
            3 => {
                if bytes.len() != 4 {
                    return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
                }
                device_count += 1;
                let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                device_instance = Some(id & 0x003f_ffff);
            }
            _ => {}
        }
    }
    if object_count != 1
        || property_count != 1
        || property.is_none()
        || array_count > 1
        || device_count > 1
    {
        return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
    }
    let reference = BacnetEventDeviceObjectPropertyReference {
        object: object.ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
        property_identifier: property
            .ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
        array_index,
        device_instance,
    };
    if reference.object.instance > 4_194_302
        || reference.object.object_type > 1_023
        || reference.property_identifier > 4_194_303
        || reference
            .device_instance
            .is_some_and(|value| value > 4_194_302)
    {
        return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
    }
    Ok(reference)
}

fn node_unsigned_list(
    node: &BacnetCreatorNode,
) -> Result<Vec<u32>, BacnetCreatorInitialValueError> {
    fn visit(
        node: &BacnetCreatorNode,
        output: &mut Vec<u32>,
    ) -> Result<(), BacnetCreatorInitialValueError> {
        match node {
            BacnetCreatorNode::Value(Value::Unsigned(value)) => output.push(
                u32::try_from(*value)
                    .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            ),
            BacnetCreatorNode::Value(Value::Enumerated(value)) => output.push(*value),
            BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) => output.push(
                decode_unsigned(bytes)
                    .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            ),
            BacnetCreatorNode::Constructed { children, .. } => {
                for child in children {
                    visit(child, output)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut values = Vec::new();
    visit(node, &mut values)?;
    if values.len() > 256 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    Ok(values)
}

fn node_bitstring(
    node: &BacnetCreatorNode,
) -> Result<BacnetEventBitStringValue, BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::BitString { unused_bits, bytes })
            if *unused_bits <= 7 && bytes.len() <= 32 =>
        {
            Ok(BacnetEventBitStringValue {
                unused_bits: *unused_bits,
                bytes: bytes.clone(),
            })
        }
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. })
            if !bytes.is_empty() && bytes.len() <= 33 && bytes[0] <= 7 =>
        {
            Ok(BacnetEventBitStringValue {
                unused_bits: bytes[0],
                bytes: bytes[1..].to_vec(),
            })
        }
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn decode_event_parameters(
    event_type: BacnetEventType,
    node: &BacnetCreatorNode,
) -> Result<BacnetEventParameters, BacnetCreatorInitialValueError> {
    let choice = match node {
        BacnetCreatorNode::Constructed { tag_number, .. } => *tag_number,
        _ => return Err(BacnetCreatorInitialValueError::UnsupportedEventParameter),
    };
    let delay = find_context(node, 0).and_then(node_unsigned).unwrap_or(0);
    let field = |tag| find_context(node, tag);
    let result = match (event_type, choice) {
        (BacnetEventType::CommandFailure, 3) => {
            let reference =
                field(1).ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
            BacnetEventParameters::CommandFailure {
                time_delay_seconds: delay,
                feedback_property_reference: decode_object_property_reference(reference)?,
            }
        }
        (BacnetEventType::ChangeOfLifeSafety, 8) => {
            let life = field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let alarm = field(2).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let mode =
                field(3).ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
            BacnetEventParameters::ChangeOfLifeSafety {
                time_delay_seconds: delay,
                list_of_life_safety_alarm_values: node_unsigned_list(life)?,
                list_of_alarm_values: node_unsigned_list(alarm)?,
                mode_property_reference: decode_object_property_reference(mode)?,
            }
        }
        (BacnetEventType::BufferReady, 10) => BacnetEventParameters::BufferReady {
            notification_threshold: field(0)
                .and_then(node_unsigned)
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            previous_notification_count: field(1)
                .and_then(node_unsigned)
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        },
        (BacnetEventType::UnsignedRange, 11) => BacnetEventParameters::UnsignedRange {
            time_delay_seconds: delay,
            low_limit: field(1)
                .and_then(node_unsigned)
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            high_limit: field(2)
                .and_then(node_unsigned)
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        },
        (BacnetEventType::OutOfRange, 5) => BacnetEventParameters::OutOfRange {
            time_delay_seconds: delay,
            low_limit: field(1)
                .and_then(node_real)
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            high_limit: field(2)
                .and_then(node_real)
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            deadband: field(3)
                .and_then(node_real)
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        },
        (BacnetEventType::ChangeOfValue, 2) => {
            let criteria = field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let criteria = match criteria {
                BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => {
                    &children[0]
                }
                other => other,
            };
            match criteria {
                BacnetCreatorNode::Constructed {
                    tag_number: 0,
                    children,
                } => {
                    let increment = children
                        .iter()
                        .find_map(node_real)
                        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
                    BacnetEventParameters::ChangeOfValue {
                        time_delay_seconds: delay,
                        increment,
                    }
                }
                BacnetCreatorNode::Constructed {
                    tag_number: 1,
                    children,
                } => {
                    let mask = children
                        .first()
                        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
                    let value = node_bitstring(mask)?;
                    BacnetEventParameters::ChangeOfValueBitmask {
                        time_delay_seconds: delay,
                        unused_bits: value.unused_bits,
                        bitmask: value.bytes,
                    }
                }
                _ => return Err(BacnetCreatorInitialValueError::UnsupportedEventParameter),
            }
        }
        (BacnetEventType::ChangeOfState, 1) => {
            let values = field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let mut property_states = Vec::new();
            if let BacnetCreatorNode::Constructed { children, .. } = values {
                for state in children {
                    let (choice, value_node) = match state {
                        BacnetCreatorNode::Constructed {
                            tag_number,
                            children,
                        } => (
                            *tag_number,
                            children
                                .first()
                                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                        ),
                        BacnetCreatorNode::Value(Value::ContextPrimitive {
                            tag_number, ..
                        }) => (*tag_number, state),
                        _ => continue,
                    };
                    let value = match choice {
                        0 => BacnetEventPropertyStateValue::Boolean(
                            node_bool(value_node)
                                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                        ),
                        11 => BacnetEventPropertyStateValue::Unsigned(u64::from(
                            node_unsigned(value_node)
                                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                        )),
                        _ => BacnetEventPropertyStateValue::Enumerated(
                            node_unsigned(value_node)
                                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                        ),
                    };
                    property_states.push(BacnetEventPropertyState { choice, value });
                }
            }
            BacnetEventParameters::ChangeOfState {
                time_delay_seconds: delay,
                monitored_states: Vec::new(),
                property_states,
            }
        }
        (BacnetEventType::ChangeOfStatusFlags, 18) => BacnetEventParameters::ChangeOfStatusFlags {
            time_delay_seconds: delay,
            selected_flags: node_bitstring(
                field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            )?,
        },
        (BacnetEventType::ChangeOfBitstring, 0) => {
            let bitmask = node_bitstring(
                field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            )?;
            let values = field(2).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let mut list = Vec::new();
            collect_bitstrings(values, &mut list)?;
            BacnetEventParameters::ChangeOfBitstring {
                time_delay_seconds: delay,
                bitmask_unused_bits: bitmask.unused_bits,
                bitmask: bitmask.bytes,
                list_of_bitstring_values: list,
            }
        }
        (BacnetEventType::ChangeOfCharacterString, 17) => {
            let values = field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let mut alarm_values = Vec::new();
            collect_character_strings(values, &mut alarm_values)?;
            BacnetEventParameters::ChangeOfCharacterString {
                time_delay_seconds: delay,
                alarm_values,
            }
        }
        (BacnetEventType::FloatingLimit, 4) => {
            let reference =
                field(1).ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
            BacnetEventParameters::FloatingLimitSetpoint {
                time_delay_seconds: delay,
                setpoint_reference: decode_object_property_reference(reference)?,
                low_diff_limit: field(2)
                    .and_then(node_real)
                    .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                high_diff_limit: field(3)
                    .and_then(node_real)
                    .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                deadband: field(4)
                    .and_then(node_real)
                    .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            }
        }
        _ => return Err(BacnetCreatorInitialValueError::UnsupportedEventParameter),
    };
    result
        .validate_for(event_type)
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(result)
}

fn collect_character_strings(
    node: &BacnetCreatorNode,
    output: &mut Vec<BacnetEventCharacterStringValue>,
) -> Result<(), BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::CharacterString { encoding, bytes }) => {
            output.push(BacnetEventCharacterStringValue {
                encoding: *encoding,
                bytes: bytes.clone(),
            });
        }
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if !bytes.is_empty() => {
            output.push(BacnetEventCharacterStringValue {
                encoding: bytes[0],
                bytes: bytes[1..].to_vec(),
            });
        }
        BacnetCreatorNode::Constructed { children, .. } => {
            for child in children {
                collect_character_strings(child, output)?;
            }
        }
        _ => {}
    }
    if output.len() > 256 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    Ok(())
}

fn collect_bitstrings(
    node: &BacnetCreatorNode,
    output: &mut Vec<BacnetEventBitStringValue>,
) -> Result<(), BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::BitString { .. })
        | BacnetCreatorNode::Value(Value::ContextPrimitive { .. }) => {
            output.push(node_bitstring(node)?)
        }
        BacnetCreatorNode::Constructed { children, .. } => {
            for child in children {
                collect_bitstrings(child, output)?;
            }
        }
        _ => {}
    }
    if output.len() > 256 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    Ok(())
}

fn notification_bitmask(
    node: &BacnetCreatorNode,
    expected_unused_bits: u8,
) -> Result<u8, BacnetCreatorInitialValueError> {
    let bits = node_bitstring(node)?;
    if bits.unused_bits != expected_unused_bits || bits.bytes.len() != 1 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    let mask = bits.bytes[0] >> expected_unused_bits;
    let unused_mask = if expected_unused_bits == 0 {
        0
    } else {
        (1u8 << expected_unused_bits) - 1
    };
    if bits.bytes[0] & unused_mask != 0 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    Ok(mask)
}

fn notification_device_object_identifier(node: &BacnetCreatorNode) -> Option<(u16, u32)> {
    match node {
        BacnetCreatorNode::Value(Value::ObjectIdentifier {
            object_type,
            instance,
        }) => Some((*object_type, *instance)),
        BacnetCreatorNode::Value(Value::ContextPrimitive {
            tag_number: 0,
            bytes,
        }) if bytes.len() == 4 => {
            let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            Some(((id >> 22) as u16, id & 0x003f_ffff))
        }
        BacnetCreatorNode::Constructed { children, .. } => children
            .iter()
            .find_map(notification_device_object_identifier),
        _ => None,
    }
}

fn notification_recipient(
    node: &BacnetCreatorNode,
) -> Result<BacnetNotificationRecipient, BacnetCreatorInitialValueError> {
    // BACnetDestination sequence: validDays[0], fromTime[1], toTime[2],
    // recipient[3], processIdentifier[4], confirmed[5], transitions[6].
    let recipient =
        find_context(node, 3).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let (object_type, device_instance) = notification_device_object_identifier(recipient)
        .ok_or(BacnetCreatorInitialValueError::InvalidObjectIdentifier)?;
    if object_type != 8 || device_instance > 4_194_302 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
    }
    let process_identifier = find_context(node, 4)
        .and_then(node_unsigned)
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let issue_confirmed_notifications = find_context(node, 5)
        .and_then(node_bool)
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let transitions_mask = notification_bitmask(
        find_context(node, 6).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        5,
    )?;
    let valid_days_mask = notification_bitmask(
        find_context(node, 0).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        1,
    )?;
    let from_time = schedule_node_time(
        find_context(node, 1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
    )?;
    let to_time = schedule_node_time(
        find_context(node, 2).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
    )?;
    if from_time.unspecified || to_time.unspecified {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    let value = BacnetNotificationRecipient {
        device_instance,
        process_identifier,
        valid_days_mask,
        from_minutes: u16::from(from_time.hour) * 60 + u16::from(from_time.minute),
        from_seconds: from_time.second,
        from_hundredths: from_time.hundredths,
        to_minutes: u16::from(to_time.hour) * 60 + u16::from(to_time.minute),
        to_seconds: to_time.second,
        to_hundredths: to_time.hundredths,
        transitions_mask,
        issue_confirmed_notifications,
    };
    value
        .validate()
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(value)
}
fn collect_notification_recipients(
    node: &BacnetCreatorNode,
    output: &mut Vec<BacnetNotificationRecipient>,
) -> Result<(), BacnetCreatorInitialValueError> {
    if (0..=6).all(|tag| find_context(node, tag).is_some()) {
        output.push(notification_recipient(node)?);
        if output.len() > 256 {
            return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
        }
        return Ok(());
    }
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        for child in children {
            collect_notification_recipients(child, output)?;
        }
    }
    Ok(())
}

pub fn decode_notification_class_creator_initial_values(
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    component: BacnetServerComponentBinding,
    folder_id: Option<String>,
) -> Result<BacnetNotificationClassDescriptor, BacnetCreatorInitialValueError> {
    if object_id.object_type != 15 || object_id.instance > 4_194_302 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
    }
    let contract =
        creator_property_contract(15).ok_or(BacnetCreatorInitialValueError::UnsupportedCreator)?;
    let properties = decode_creator_initial_properties(
        encoded,
        contract.supported_properties,
        &[86, 1, 102, 17],
    )?;
    let notification_class =
        property_u32(encoded, 17)?.ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    if notification_class != object_id.instance {
        return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
    }
    let priorities_values = property_values(encoded, 86)?
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let priorities: Vec<u8> = priorities_values
        .iter()
        .filter_map(|value| match value {
            Value::Unsigned(value) => u8::try_from(*value).ok(),
            _ => None,
        })
        .collect();
    let priorities: [u8; 3] = priorities
        .try_into()
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    if priorities
        .iter()
        .any(|priority| !(1..=16).contains(priority))
    {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    let ack_required_mask = property_bitmask(encoded, 1)?
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let mut recipients = Vec::new();
    collect_notification_recipients(
        properties
            .get(&102)
            .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        &mut recipients,
    )?;
    let descriptor = BacnetNotificationClassDescriptor {
        id: object_id,
        object_name: property_string(encoded, 77)?
            .unwrap_or_else(|| format!("notificationClass_{}", object_id.instance)),
        description: property_string(encoded, 28)?.unwrap_or_default(),
        component,
        priorities,
        ack_required_mask,
        recipients,
        folder_id,
        revision: 1,
    };
    descriptor
        .validate()
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(descriptor)
}

pub fn create_notification_class_from_initial_values(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    component: BacnetServerComponentBinding,
    folder_id: Option<String>,
) -> Result<BacnetObjectId, BacnetCreatorInitialValueError> {
    let descriptor =
        decode_notification_class_creator_initial_values(object_id, encoded, component, folder_id)?;
    create_notification_class_object_at_instance(
        device,
        policy,
        descriptor,
        Some(object_id.instance),
    )
    .map_err(BacnetCreatorInitialValueError::Lifecycle)
}

fn calendar_collect_entries(
    node: &BacnetCreatorNode,
    output: &mut Vec<BacnetCalendarEntry>,
) -> Result<(), BacnetCreatorInitialValueError> {
    let entry = match node {
        BacnetCreatorNode::Value(Value::Date(_))
        | BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 0, .. })
        | BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 2, .. })
        | BacnetCreatorNode::Constructed { tag_number: 0, .. }
        | BacnetCreatorNode::Constructed { tag_number: 1, .. }
        | BacnetCreatorNode::Constructed { tag_number: 2, .. } => {
            Some(schedule_decode_calendar_entry(node)?)
        }
        BacnetCreatorNode::Constructed { .. } => None,
        _ => None,
    };
    if let Some(entry) = entry {
        output.push(entry);
        if output.len() > 4_096 {
            return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
        }
        return Ok(());
    }
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        for child in children {
            calendar_collect_entries(child, output)?;
        }
    }
    Ok(())
}

pub fn decode_calendar_creator_initial_values(
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    component: BacnetServerComponentBinding,
    folder_id: Option<String>,
) -> Result<BacnetCalendarCreateSpec, BacnetCreatorInitialValueError> {
    if object_id.object_type != 6 || object_id.instance > 4_194_302 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
    }
    let contract =
        creator_property_contract(6).ok_or(BacnetCreatorInitialValueError::UnsupportedCreator)?;
    let properties = if encoded.is_empty() {
        BTreeMap::new()
    } else {
        decode_creator_initial_properties(encoded, contract.supported_properties, &[])?
    };
    let mut date_list = Vec::new();
    if let Some(node) = properties.get(&23) {
        calendar_collect_entries(node, &mut date_list)?;
    }
    let object_name =
        property_string(encoded, 77)?.unwrap_or_else(|| format!("calendar_{}", object_id.instance));
    let description = property_string(encoded, 28)?.unwrap_or_default();
    Ok(BacnetCalendarCreateSpec {
        object_name,
        description,
        component,
        date_list,
        folder_id,
    })
}

pub fn create_calendar_from_initial_values(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    component: BacnetServerComponentBinding,
    folder_id: Option<String>,
) -> Result<BacnetObjectId, BacnetCreatorInitialValueError> {
    let spec = decode_calendar_creator_initial_values(object_id, encoded, component, folder_id)?;
    crate::bacnet_server_object_lifecycle::create_calendar_object_at_instance(
        device,
        policy,
        spec,
        Some(object_id.instance),
    )
    .map_err(BacnetCreatorInitialValueError::Lifecycle)
}

fn decode_event_type(value: u32) -> Result<BacnetEventType, BacnetCreatorInitialValueError> {
    Ok(match value {
        0 => BacnetEventType::ChangeOfBitstring,
        1 => BacnetEventType::ChangeOfState,
        2 => BacnetEventType::ChangeOfValue,
        3 => BacnetEventType::CommandFailure,
        4 => BacnetEventType::FloatingLimit,
        5 => BacnetEventType::OutOfRange,
        8 => BacnetEventType::ChangeOfLifeSafety,
        10 => BacnetEventType::BufferReady,
        11 => BacnetEventType::UnsignedRange,
        13 => BacnetEventType::AccessEvent,
        14 => BacnetEventType::DoubleOutOfRange,
        15 => BacnetEventType::SignedOutOfRange,
        16 => BacnetEventType::UnsignedOutOfRange,
        17 => BacnetEventType::ChangeOfCharacterString,
        18 => BacnetEventType::ChangeOfStatusFlags,
        _ => return Err(BacnetCreatorInitialValueError::UnsupportedEventType),
    })
}

fn decode_notify_type(value: u32) -> Result<BacnetNotifyType, BacnetCreatorInitialValueError> {
    match value {
        0 => Ok(BacnetNotifyType::Alarm),
        1 => Ok(BacnetNotifyType::Event),
        2 => Ok(BacnetNotifyType::AckNotification),
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

pub fn decode_event_enrollment_initial_values(
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    component: BacnetServerComponentBinding,
    folder_id: Option<String>,
) -> Result<BacnetEventEnrollmentDescriptor, BacnetCreatorInitialValueError> {
    if object_id.object_type != 9 || object_id.instance > 4_194_302 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
    }
    let contract =
        creator_property_contract(9).ok_or(BacnetCreatorInitialValueError::UnsupportedCreator)?;
    let properties = decode_creator_initial_properties(
        encoded,
        contract.supported_properties,
        &[78, 17, 72, 83, 37],
    )?;

    let object_name = property_string(encoded, 77)?
        .unwrap_or_else(|| format!("EventEnrollment_{}", object_id.instance));
    let description = property_string(encoded, 28)?.unwrap_or_default();
    let monitored_reference_node = properties
        .get(&78)
        .ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
    let monitored_reference = decode_object_property_reference(monitored_reference_node)?;
    if monitored_reference.device_instance.is_some() {
        return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
    }
    let notification_class_instance =
        property_u32(encoded, 17)?.ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    if notification_class_instance > 4_194_302 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
    }
    let notify_type = decode_notify_type(
        property_u32(encoded, 72)?.ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
    )?;
    let event_type = decode_event_type(
        property_u32(encoded, 37)?.ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
    )?;
    let parameters = properties
        .get(&83)
        .ok_or(BacnetCreatorInitialValueError::UnsupportedEventParameter)?;
    let event_parameters = decode_event_parameters(event_type, parameters)?;
    let event_enable_mask = property_bitmask(encoded, 35)?.unwrap_or(0);
    let event_detection_enable = property_bool(encoded, 353)?.unwrap_or(false);

    let descriptor = BacnetEventEnrollmentDescriptor {
        id: object_id,
        object_name,
        description,
        component,
        monitored_object: monitored_reference.object,
        monitored_property: BacnetEventPropertyReference {
            property_identifier: monitored_reference.property_identifier,
            array_index: monitored_reference.array_index,
        },
        event_type,
        event_parameters,
        notification_class: BacnetObjectId {
            object_type: 15,
            instance: notification_class_instance,
        },
        notify_type,
        event_detection_enable,
        event_enable_mask,
        folder_id,
        revision: 1,
    };
    descriptor
        .validate()
        .map_err(|_| BacnetCreatorInitialValueError::InvalidEventDescriptor)?;
    Ok(descriptor)
}

pub fn create_event_enrollment_from_initial_values(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    component: BacnetServerComponentBinding,
    folder_id: Option<String>,
) -> Result<BacnetObjectId, BacnetCreatorInitialValueError> {
    let descriptor =
        decode_event_enrollment_initial_values(object_id, encoded, component, folder_id)?;
    create_event_enrollment_object_at_instance(device, policy, descriptor, Some(object_id.instance))
        .map_err(BacnetCreatorInitialValueError::Lifecycle)
}

fn schedule_node_date(
    node: &BacnetCreatorNode,
) -> Result<ScheduleDate, BacnetCreatorInitialValueError> {
    let bytes = match node {
        BacnetCreatorNode::Value(Value::Date(date)) => *date,
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 => {
            [bytes[0], bytes[1], bytes[2], bytes[3]]
        }
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => {
            return schedule_node_date(&children[0])
        }
        _ => return Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    };
    if bytes == [u8::MAX; 4] {
        return Ok(ScheduleDate {
            year: 2155,
            month: u8::MAX,
            day: u8::MAX,
        });
    }
    let date = ScheduleDate {
        year: 1900 + u16::from(bytes[0]),
        month: bytes[1],
        day: bytes[2],
    };
    date.validate()
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(date)
}

fn schedule_node_calendar_date(
    node: &BacnetCreatorNode,
) -> Result<BacnetCalendarDate, BacnetCreatorInitialValueError> {
    let bytes = match node {
        BacnetCreatorNode::Value(Value::Date(date)) => *date,
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 => {
            [bytes[0], bytes[1], bytes[2], bytes[3]]
        }
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => {
            return schedule_node_calendar_date(&children[0])
        }
        _ => return Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    };
    let date = BacnetCalendarDate {
        year: bytes[0],
        month: bytes[1],
        day: bytes[2],
        weekday: bytes[3],
    };
    date.validate()
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(date)
}

fn schedule_node_time(
    node: &BacnetCreatorNode,
) -> Result<BacnetScheduleTime, BacnetCreatorInitialValueError> {
    let bytes = match node {
        BacnetCreatorNode::Value(Value::Time(time)) => *time,
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 => {
            [bytes[0], bytes[1], bytes[2], bytes[3]]
        }
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => {
            return schedule_node_time(&children[0])
        }
        _ => return Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    };
    let time = BacnetScheduleTime {
        hour: bytes[0],
        minute: bytes[1],
        second: bytes[2],
        hundredths: bytes[3],
        unspecified: bytes == [u8::MAX; 4],
    };
    time.validate()
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(time)
}

fn schedule_node_value(
    node: &BacnetCreatorNode,
) -> Result<ScheduleValue, BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::Null) => Ok(ScheduleValue::Null),
        BacnetCreatorNode::Value(Value::Boolean(value)) => Ok(ScheduleValue::Boolean(*value)),
        BacnetCreatorNode::Value(Value::Unsigned(value)) => Ok(ScheduleValue::Unsigned(
            u32::try_from(*value)
                .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        )),
        BacnetCreatorNode::Value(Value::Signed(value)) => Ok(ScheduleValue::Signed(
            i32::try_from(*value)
                .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        )),
        BacnetCreatorNode::Value(Value::Real(value)) if value.is_finite() => {
            Ok(ScheduleValue::Real(f64::from(*value)))
        }
        BacnetCreatorNode::Value(Value::Double(value)) if value.is_finite() => {
            Ok(ScheduleValue::Real(*value))
        }
        BacnetCreatorNode::Value(Value::Enumerated(value)) => Ok(ScheduleValue::Enumerated(*value)),
        BacnetCreatorNode::Value(Value::CharacterString { encoding, bytes }) => Ok(
            ScheduleValue::String(decode_bacnet_character_string(*encoding, bytes)?),
        ),
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => {
            schedule_node_value(&children[0])
        }
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn schedule_find_time_value(
    node: &BacnetCreatorNode,
) -> Option<(BacnetScheduleTime, ScheduleValue)> {
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        let time_node = find_context(node, 0).or_else(|| {
            children
                .iter()
                .find(|child| matches!(child, BacnetCreatorNode::Value(Value::Time(_))))
        })?;
        let value_node = find_context(node, 1).or_else(|| {
            children.iter().find(|child| {
                !matches!(child, BacnetCreatorNode::Value(Value::Time(_)))
                    && schedule_node_value(child).is_ok()
            })
        })?;
        let time = schedule_node_time(time_node).ok()?;
        let value = schedule_node_value(value_node).ok()?;
        return Some((time, value));
    }
    None
}

fn schedule_collect_time_values(
    node: &BacnetCreatorNode,
    output: &mut Vec<BacnetScheduleWireTimeValue>,
) -> Result<(), BacnetCreatorInitialValueError> {
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        let direct_times = children
            .iter()
            .filter(|child| matches!(child, BacnetCreatorNode::Value(Value::Time(_))))
            .count();
        if direct_times > 1 {
            let mut index = 0usize;
            while index < children.len() {
                if matches!(&children[index], BacnetCreatorNode::Value(Value::Time(_))) {
                    let time = schedule_node_time(&children[index])?;
                    index += 1;
                    let value_node = children
                        .get(index)
                        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
                    let value = schedule_node_value(value_node)?;
                    output.push(BacnetScheduleWireTimeValue { time, value });
                    index += 1;
                } else {
                    schedule_collect_time_values(&children[index], output)?;
                    index += 1;
                }
                if output.len() > 48 {
                    return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
                }
            }
            return Ok(());
        }
    }
    if let Some((time, value)) = schedule_find_time_value(node) {
        output.push(BacnetScheduleWireTimeValue { time, value });
        if output.len() > 48 {
            return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
        }
        return Ok(());
    }
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        for child in children {
            schedule_collect_time_values(child, output)?;
        }
    }
    Ok(())
}

fn schedule_daily_program(
    node: &BacnetCreatorNode,
) -> Result<BacnetScheduleWireDailyProgram, BacnetCreatorInitialValueError> {
    let mut entries = Vec::new();
    schedule_collect_time_values(node, &mut entries)?;
    Ok(BacnetScheduleWireDailyProgram { entries })
}

fn schedule_find_weekly_days<'a>(node: &'a BacnetCreatorNode) -> Option<&'a [BacnetCreatorNode]> {
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        if children.len() == 7
            && children
                .iter()
                .all(|child| matches!(child, BacnetCreatorNode::Constructed { .. }))
        {
            return Some(children);
        }
        if children.len() == 1 {
            return schedule_find_weekly_days(&children[0]);
        }
    }
    None
}

fn schedule_date_range(
    node: &BacnetCreatorNode,
) -> Result<ScheduleDateRange, BacnetCreatorInitialValueError> {
    if let (Some(start), Some(end)) = (find_context(node, 0), find_context(node, 1)) {
        return Ok(ScheduleDateRange {
            start: schedule_node_date(start)?,
            end: schedule_node_date(end)?,
        });
    }
    fn collect_dates(
        node: &BacnetCreatorNode,
        output: &mut Vec<ScheduleDate>,
    ) -> Result<(), BacnetCreatorInitialValueError> {
        match node {
            BacnetCreatorNode::Value(Value::Date(_)) => output.push(schedule_node_date(node)?),
            BacnetCreatorNode::Constructed { children, .. } => {
                for child in children {
                    collect_dates(child, output)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut dates = Vec::new();
    collect_dates(node, &mut dates)?;
    if dates.len() != 2 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    Ok(ScheduleDateRange {
        start: dates[0],
        end: dates[1],
    })
}

fn schedule_object_property_reference(
    node: &BacnetCreatorNode,
) -> Result<ScheduleObjectPropertyReference, BacnetCreatorInitialValueError> {
    let mut fields = Vec::new();
    collect_context_primitives(node, &mut fields);
    let mut object = None;
    let mut property = None;
    let mut array_index = None;
    let mut has_device = false;
    let mut object_count = 0usize;
    let mut property_count = 0usize;
    let mut array_count = 0usize;
    for (tag, bytes) in fields {
        match tag {
            0 => {
                if bytes.len() != 4 {
                    return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
                }
                object_count += 1;
                let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                object = Some(((id >> 22) as u16, id & 0x003f_ffff));
            }
            1 => {
                property_count += 1;
                property = Some(
                    decode_unsigned(&bytes)
                        .ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
                );
            }
            2 => {
                array_count += 1;
                array_index = Some(
                    decode_unsigned(&bytes)
                        .ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
                );
            }
            3 => has_device = true,
            _ => {}
        }
    }
    if object_count != 1 || property_count != 1 || property.is_none() || array_count > 1 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
    }
    if has_device {
        return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
    }
    let (object_type, object_instance) =
        object.ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
    let reference = ScheduleObjectPropertyReference {
        object_type,
        object_instance,
        property_id: property
            .ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
        array_index,
    };
    Ok(reference)
}

fn schedule_collect_references(
    node: &BacnetCreatorNode,
    output: &mut Vec<ScheduleObjectPropertyReference>,
) -> Result<(), BacnetCreatorInitialValueError> {
    let direct_reference = match node {
        BacnetCreatorNode::Constructed { children, .. } => {
            let has_object = children.iter().any(|child| matches!(
                child, BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 0, bytes }) if bytes.len() == 4
            ));
            let has_property = children.iter().any(|child| {
                matches!(
                    child,
                    BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 1, .. })
                )
            });
            has_object && has_property
        }
        _ => false,
    };
    if direct_reference {
        output.push(schedule_object_property_reference(node)?);
        if output.len() > 256 {
            return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
        }
        return Ok(());
    }
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        for child in children {
            schedule_collect_references(child, output)?;
        }
    }
    Ok(())
}

fn schedule_find_object_identifier(node: &BacnetCreatorNode) -> Option<(u16, u32)> {
    match node {
        BacnetCreatorNode::Value(Value::ObjectIdentifier {
            object_type,
            instance,
        }) => Some((*object_type, *instance)),
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 => {
            let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            Some(((id >> 22) as u16, id & 0x003f_ffff))
        }
        BacnetCreatorNode::Constructed { children, .. } => {
            children.iter().find_map(schedule_find_object_identifier)
        }
        _ => None,
    }
}

fn schedule_decode_calendar_entry(
    node: &BacnetCreatorNode,
) -> Result<BacnetCalendarEntry, BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::Date(_))
        | BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 0, .. }) => {
            Ok(BacnetCalendarEntry::Date {
                date: schedule_node_calendar_date(node)?,
            })
        }
        BacnetCreatorNode::Constructed {
            tag_number: 0,
            children,
        } => {
            let date = children
                .first()
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            Ok(BacnetCalendarEntry::Date {
                date: schedule_node_calendar_date(date)?,
            })
        }
        BacnetCreatorNode::Constructed { tag_number: 1, .. } => {
            let range = schedule_date_range(node)?;
            let start = BacnetCalendarDate {
                year: u8::try_from(range.start.year.saturating_sub(1900))
                    .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                month: range.start.month,
                day: range.start.day,
                weekday: u8::MAX,
            };
            let end = BacnetCalendarDate {
                year: u8::try_from(range.end.year.saturating_sub(1900))
                    .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                month: range.end.month,
                day: range.end.day,
                weekday: u8::MAX,
            };
            Ok(BacnetCalendarEntry::DateRange { start, end })
        }
        BacnetCreatorNode::Constructed { tag_number: 2, .. } => {
            let month = find_context(node, 0)
                .and_then(node_unsigned)
                .and_then(|v| u8::try_from(v).ok())
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let week = find_context(node, 1)
                .and_then(node_unsigned)
                .and_then(|v| u8::try_from(v).ok())
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let weekday = find_context(node, 2)
                .and_then(node_unsigned)
                .and_then(|v| u8::try_from(v).ok())
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            Ok(BacnetCalendarEntry::WeekNDay {
                month,
                week,
                weekday,
            })
        }
        BacnetCreatorNode::Value(Value::ContextPrimitive {
            tag_number: 2,
            bytes,
        }) if bytes.len() == 3 => Ok(BacnetCalendarEntry::WeekNDay {
            month: bytes[0],
            week: bytes[1],
            weekday: bytes[2],
        }),
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn schedule_decode_exception_date(
    node: &BacnetCreatorNode,
) -> Result<ScheduleExceptionDate, BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Constructed {
            tag_number: 0,
            children,
        } => {
            let entry = children
                .first()
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            Ok(ScheduleExceptionDate::CalendarEntry {
                entry: schedule_decode_calendar_entry(entry)?,
            })
        }
        BacnetCreatorNode::Constructed { tag_number: 2, .. } => {
            Ok(ScheduleExceptionDate::DateRange {
                range: schedule_date_range(node)?,
            })
        }
        BacnetCreatorNode::Constructed { tag_number: 1, .. }
        | BacnetCreatorNode::Value(Value::ObjectIdentifier { .. })
        | BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 1, .. }) => {
            let (object_type, instance) = schedule_find_object_identifier(node)
                .ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
            if object_type != 6 || instance > 4_194_302 {
                return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
            }
            Ok(ScheduleExceptionDate::CalendarReference { instance })
        }
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}
fn schedule_decode_exception(
    node: &BacnetCreatorNode,
) -> Result<BacnetScheduleWireException, BacnetCreatorInitialValueError> {
    let period =
        find_context(node, 0).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let period_choices: Vec<&BacnetCreatorNode> = match period {
        BacnetCreatorNode::Constructed { children, .. } if children.len() > 1 => {
            children.iter().collect()
        }
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => {
            vec![&children[0]]
        }
        _ => vec![period],
    };
    let dates = period_choices
        .iter()
        .map(|choice| schedule_decode_exception_date(choice))
        .collect::<Result<Vec<_>, _>>()?;
    let daily =
        find_context(node, 1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let daily_program = schedule_daily_program(daily)?;
    let event_priority = find_context(node, 2)
        .and_then(node_unsigned)
        .and_then(|value| u8::try_from(value).ok())
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(BacnetScheduleWireException {
        dates,
        daily_program,
        event_priority,
    })
}

fn schedule_collect_exceptions(
    node: &BacnetCreatorNode,
    output: &mut Vec<BacnetScheduleWireException>,
) -> Result<(), BacnetCreatorInitialValueError> {
    if find_context(node, 0).is_some()
        && find_context(node, 1).is_some()
        && find_context(node, 2).is_some()
    {
        output.push(schedule_decode_exception(node)?);
        if output.len() > 256 {
            return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
        }
        return Ok(());
    }
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        for child in children {
            schedule_collect_exceptions(child, output)?;
        }
    }
    Ok(())
}

fn schedule_property_value(
    properties: &BTreeMap<u32, BacnetCreatorNode>,
    property_id: u32,
) -> Result<ScheduleValue, BacnetCreatorInitialValueError> {
    let node = properties
        .get(&property_id)
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    schedule_node_value(node)
}

fn schedule_data_type(value_type: ScheduleValueType) -> BacnetScheduleDataType {
    match value_type {
        ScheduleValueType::Boolean => BacnetScheduleDataType::Boolean,
        ScheduleValueType::Unsigned => BacnetScheduleDataType::Unsigned,
        ScheduleValueType::Signed => BacnetScheduleDataType::Signed,
        ScheduleValueType::Real => BacnetScheduleDataType::Real,
        ScheduleValueType::Enumerated => BacnetScheduleDataType::Enumerated,
        ScheduleValueType::String => BacnetScheduleDataType::String,
    }
}

pub fn decode_schedule_creator_initial_values(
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    binding: crate::bacnet_server_resources::BacnetScheduleBinding,
    folder_id: Option<String>,
) -> Result<BacnetScheduleCreateSpec, BacnetCreatorInitialValueError> {
    if object_id.object_type != 17 || object_id.instance > 4_194_302 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
    }
    let contract =
        creator_property_contract(17).ok_or(BacnetCreatorInitialValueError::UnsupportedCreator)?;
    let properties = decode_creator_initial_properties(
        encoded,
        contract.supported_properties,
        &[32, 123, 54, 88, 174],
    )?;

    let decoded_for_inference = encoded
        .iter()
        .filter(|(property, _)| matches!(*property, 85 | 174 | 123 | 38 | 54))
        .map(|(property, bytes)| {
            decode_application_values(bytes)
                .map(|values| (*property, values))
                .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let value_type = infer_niagara_schedule_value_type_with_reference_lookup(
        &decoded_for_inference,
        |object_type, property_id| {
            crate::bacnet_niagara_property_catalog::niagara_property_asn_type(
                u32::from(object_type),
                property_id,
            )
            .and_then(|value| u32::try_from(value).ok())
        },
    )
    .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;

    let effective_period = schedule_date_range(
        properties
            .get(&32)
            .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
    )?;
    let weekly_node = properties
        .get(&123)
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let days = schedule_find_weekly_days(weekly_node)
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let mut weekly_days = Vec::with_capacity(7);
    for day in days {
        weekly_days.push(schedule_daily_program(day)?);
    }
    let weekly_schedule = BacnetScheduleWireWeeklyProgram {
        days: weekly_days
            .try_into()
            .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?,
    };

    let mut references = Vec::new();
    schedule_collect_references(
        properties
            .get(&54)
            .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        &mut references,
    )?;
    let mut exceptions = Vec::new();
    if let Some(node) = properties.get(&38) {
        schedule_collect_exceptions(node, &mut exceptions)?;
    }
    let schedule_default = schedule_property_value(&properties, 174)?;
    let present_value = properties
        .get(&85)
        .map(schedule_node_value)
        .transpose()?
        .unwrap_or(ScheduleValue::Null);
    let out_of_service = match properties.get(&81) {
        Some(node) => {
            node_bool(node).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?
        }
        None => false,
    };
    let priority_for_writing = property_u32(encoded, 88)?
        .and_then(|value| u8::try_from(value).ok())
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let calendar_reference = exceptions
        .iter()
        .flat_map(|exception| exception.dates.iter())
        .find_map(|date| match date {
            ScheduleExceptionDate::CalendarReference { instance } => Some(*instance),
            _ => None,
        });

    let wire_program = BacnetScheduleWireProgram {
        value_type,
        present_value,
        out_of_service,
        effective_period,
        weekly_schedule,
        exception_schedule: exceptions,
        schedule_default,
        list_of_object_property_references: references,
        priority_for_writing,
        calendar_reference,
    };
    wire_program
        .validate()
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;

    let object_name =
        property_string(encoded, 77)?.unwrap_or_else(|| format!("schedule_{}", object_id.instance));
    let description = property_string(encoded, 28)?.unwrap_or_default();
    let program = (|| {
        let weekly_schedule = wire_program
            .weekly_schedule
            .exact_minute_projection(value_type)
            .ok()?;
        let mut exception_schedule = Vec::with_capacity(wire_program.exception_schedule.len());
        for exception in &wire_program.exception_schedule {
            let daily_program = exception
                .daily_program
                .exact_minute_projection(value_type)
                .ok()?;
            exception_schedule.push(ScheduleException {
                dates: exception.dates.clone(),
                daily_program,
                event_priority: exception.event_priority,
            });
        }
        Some(BacnetScheduleProgram {
            value_type,
            effective_period: wire_program.effective_period.clone(),
            weekly_schedule,
            exception_schedule,
            schedule_default: wire_program.schedule_default.clone(),
            list_of_object_property_references: wire_program
                .list_of_object_property_references
                .clone(),
            priority_for_writing,
            calendar_reference,
        })
    })();

    Ok(BacnetScheduleCreateSpec {
        object_name,
        description,
        data_type: schedule_data_type(value_type),
        binding,
        folder_id,
        program,
        wire_program: Some(wire_program),
    })
}

pub fn create_schedule_from_initial_values(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    binding: crate::bacnet_server_resources::BacnetScheduleBinding,
    folder_id: Option<String>,
) -> Result<BacnetObjectId, BacnetCreatorInitialValueError> {
    let spec = decode_schedule_creator_initial_values(object_id, encoded, binding, folder_id)?;
    create_schedule_object_at_instance(device, policy, spec, Some(object_id.instance))
        .map_err(BacnetCreatorInitialValueError::Lifecycle)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTrendLogCreatorInitialValues {
    pub object_name: String,
    pub description: String,
    pub log_kind: BacnetTrendLogKind,
    pub log_device_object_properties: Vec<TrendLogMultipleReference>,
    pub enable: bool,
    pub stop_when_full: bool,
    pub log_interval: Option<u32>,
    pub client_cov_increment: Option<f64>,
    pub cov_resubscription_interval: Option<u32>,
    pub start_time: Option<crate::bacnet_trend_log_records::TrendLogTimestamp>,
    pub stop_time: Option<crate::bacnet_trend_log_records::TrendLogTimestamp>,
    pub notification_class: Option<u32>,
    pub event_enable_mask: Option<u8>,
    pub notify_type: Option<BacnetNotifyType>,
    /// Niagara Creator properties not yet projected into the history archive
    /// descriptor are preserved byte-for-byte for Station Manager extensions.
    pub extension_properties: BTreeMap<u32, Vec<u8>>,
    pub raw_properties: BTreeMap<u32, Vec<u8>>,
}

impl BacnetTrendLogCreatorInitialValues {
    pub fn validate(&self) -> Result<(), BacnetCreatorInitialValueError> {
        if self.object_name.trim().is_empty()
            || self.object_name.len() > 255
            || self.description.len() > 1_024
            || self.log_device_object_properties.is_empty()
            || (self.log_kind == BacnetTrendLogKind::TrendLog
                && self.log_device_object_properties.len() != 1)
            || self.log_device_object_properties.len() > 256
            || self
                .client_cov_increment
                .is_some_and(|value| !value.is_finite() || value < 0.0)
            || self.log_interval.is_some_and(|value| value > 86_400_000)
            || self
                .cov_resubscription_interval
                .is_some_and(|value| value > 86_400)
            || self
                .notification_class
                .is_some_and(|value| value > 4_194_302)
            || self
                .event_enable_mask
                .is_some_and(|value| value & !0x07 != 0)
        {
            return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
        }
        let mut references = BTreeSet::new();
        for reference in &self.log_device_object_properties {
            reference
                .validate()
                .map_err(|_| BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
            if !references.insert(*reference) {
                return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
            }
        }
        if let (
            Some(crate::bacnet_trend_log_records::TrendLogTimestamp::DateTime {
                date: start_date,
                time: start_time,
            }),
            Some(crate::bacnet_trend_log_records::TrendLogTimestamp::DateTime {
                date: stop_date,
                time: stop_time,
            }),
        ) = (&self.start_time, &self.stop_time)
        {
            if (start_date, start_time) > (stop_date, stop_time) {
                return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
            }
        }
        if let Some(timestamp) = &self.start_time {
            timestamp
                .validate()
                .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
        }
        if let Some(timestamp) = &self.stop_time {
            timestamp
                .validate()
                .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
        }
        if self.extension_properties.len() > 64
            || self
                .extension_properties
                .iter()
                .any(|(id, bytes)| *id > 4_194_303 || bytes.is_empty() || bytes.len() > 65_536)
            || self.raw_properties.len() > 64
            || self
                .raw_properties
                .iter()
                .any(|(id, bytes)| *id > 4_194_303 || bytes.is_empty() || bytes.len() > 65_536)
        {
            return Err(BacnetCreatorInitialValueError::InvalidPropertySet);
        }
        Ok(())
    }

    pub fn history_export_descriptor(
        &self,
        object_id: BacnetObjectId,
        buffer_size: u32,
        histories: Vec<BacnetHistoryBinding>,
        folder_id: Option<String>,
    ) -> Result<BacnetHistoryExportDescriptor, BacnetCreatorInitialValueError> {
        if object_id.object_type != self.log_kind.object_type_id()
            || histories.len() != self.log_device_object_properties.len()
            || histories.is_empty()
            || histories.len() > 256
        {
            return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
        }
        let descriptor = BacnetHistoryExportDescriptor {
            object_instance: object_id.instance,
            object_name: self.object_name.clone(),
            description: self.description.clone(),
            log_kind: self.log_kind,
            record_mode: if self.log_kind == BacnetTrendLogKind::TrendLog {
                BacnetHistoryRecordMode::TimestampedValue
            } else {
                BacnetHistoryRecordMode::TimestampedMultiValue
            },
            histories,
            buffer_size,
            stop_when_full: self.stop_when_full,
            enable: self.enable,
            folder_id,
            property_revision: 1,
            creator_initial_properties: self.raw_properties.clone(),
        };
        descriptor
            .validate()
            .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
        Ok(descriptor)
    }
}

fn property_real(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<Option<f64>, BacnetCreatorInitialValueError> {
    let Some(values) = property_values(encoded, property_id)? else {
        return Ok(None);
    };
    if values.len() != 1 {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    let value = match &values[0] {
        Value::Real(value) => f64::from(*value),
        Value::Double(value) => *value,
        _ => return Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    };
    if !value.is_finite() {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    }
    Ok(Some(value))
}

fn property_datetime(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<
    Option<crate::bacnet_trend_log_records::TrendLogTimestamp>,
    BacnetCreatorInitialValueError,
> {
    let Some(values) = property_values(encoded, property_id)? else {
        return Ok(None);
    };
    let date = values.iter().find_map(|value| match value {
        Value::Date(date) => Some(*date),
        _ => None,
    });
    let time = values.iter().find_map(|value| match value {
        Value::Time(time) => Some(*time),
        _ => None,
    });
    let (Some(date), Some(time)) = (date, time) else {
        return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
    };
    let timestamp = crate::bacnet_trend_log_records::TrendLogTimestamp::DateTime { date, time };
    timestamp
        .validate()
        .map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(Some(timestamp))
}

fn trend_log_collect_references(
    node: &BacnetCreatorNode,
    output: &mut Vec<TrendLogMultipleReference>,
) -> Result<(), BacnetCreatorInitialValueError> {
    let direct = match node {
        BacnetCreatorNode::Constructed { children, .. } => {
            children.iter().any(|child| matches!(
                child, BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 0, bytes }) if bytes.len() == 4
            )) && children.iter().any(|child| matches!(
                child, BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 1, .. })
            ))
        }
        _ => false,
    };
    if direct {
        let reference = decode_object_property_reference(node)?;
        let value = TrendLogMultipleReference {
            device_identifier: reference.device_instance,
            object_type: reference.object.object_type,
            object_instance: reference.object.instance,
            property_id: reference.property_identifier,
            array_index: reference.array_index,
        };
        value
            .validate()
            .map_err(|_| BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
        output.push(value);
        if output.len() > 256 {
            return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
        }
        return Ok(());
    }
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        for child in children {
            trend_log_collect_references(child, output)?;
        }
    }
    Ok(())
}

fn trend_log_kind_for_object_type(
    object_type: u16,
) -> Result<BacnetTrendLogKind, BacnetCreatorInitialValueError> {
    match object_type {
        20 => Ok(BacnetTrendLogKind::TrendLog),
        27 => Ok(BacnetTrendLogKind::TrendLogMultiple),
        _ => Err(BacnetCreatorInitialValueError::UnsupportedCreator),
    }
}

pub fn decode_trend_log_creator_initial_values(
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
) -> Result<BacnetTrendLogCreatorInitialValues, BacnetCreatorInitialValueError> {
    if object_id.instance > 4_194_302 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
    }
    let log_kind = trend_log_kind_for_object_type(object_id.object_type)?;
    // Niagara registers a dynamic Creator only for TrendLog (20), not
    // TrendLogMultiple (27). The shared Log_DeviceObject_Property decoder is
    // nevertheless required when reconstructing an already-exported
    // TrendLogMultiple descriptor; reuse the TrendLog property schema without
    // registering object type 27 as a CreateObject Creator.
    let creator_contract_type = if object_id.object_type == 27 {
        20
    } else {
        object_id.object_type
    };
    let contract = creator_property_contract(creator_contract_type)
        .ok_or(BacnetCreatorInitialValueError::UnsupportedCreator)?;
    let properties =
        decode_creator_initial_properties(encoded, contract.supported_properties, &[132])?;
    let mut references = Vec::new();
    trend_log_collect_references(
        properties
            .get(&132)
            .ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
        &mut references,
    )?;
    let object_name =
        property_string(encoded, 77)?.unwrap_or_else(|| format!("TrendLog_{}", object_id.instance));
    let description = property_string(encoded, 28)?.unwrap_or_default();
    let enable = match properties.get(&133) {
        Some(node) => {
            node_bool(node).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?
        }
        None => false,
    };
    let stop_when_full = match properties.get(&144) {
        Some(node) => {
            node_bool(node).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?
        }
        None => false,
    };
    let mut extension_properties = BTreeMap::new();
    for (property_id, bytes) in encoded {
        if !matches!(
            *property_id,
            77 | 28 | 132 | 133 | 134 | 127 | 128 | 142 | 143 | 144 | 17 | 35 | 72
        ) {
            extension_properties.insert(*property_id, bytes.clone());
        }
    }
    let initial_values = BacnetTrendLogCreatorInitialValues {
        object_name,
        description,
        log_kind,
        log_device_object_properties: references,
        enable,
        stop_when_full,
        log_interval: property_u32(encoded, 134)?,
        client_cov_increment: property_real(encoded, 127)?,
        cov_resubscription_interval: property_u32(encoded, 128)?,
        start_time: property_datetime(encoded, 142)?,
        stop_time: property_datetime(encoded, 143)?,
        notification_class: property_u32(encoded, 17)?,
        event_enable_mask: property_bitmask(encoded, 35)?,
        notify_type: property_u32(encoded, 72)?
            .map(decode_notify_type)
            .transpose()?,
        extension_properties,
        raw_properties: encoded
            .iter()
            .map(|(id, bytes)| (*id, bytes.clone()))
            .collect(),
    };
    initial_values.validate()?;
    Ok(initial_values)
}

pub fn decode_trend_log_settings_from_descriptor(
    descriptor: &BacnetHistoryExportDescriptor,
) -> Result<BacnetTrendLogCreatorInitialValues, BacnetCreatorInitialValueError> {
    let object_id = BacnetObjectId {
        object_type: descriptor.log_kind.object_type_id(),
        instance: descriptor.object_instance,
    };
    let encoded = descriptor
        .creator_initial_properties
        .iter()
        .map(|(property_id, bytes)| (*property_id, bytes.clone()))
        .collect::<Vec<_>>();
    let mut settings = decode_trend_log_creator_initial_values(object_id, &encoded)?;
    settings.object_name = descriptor.object_name.clone();
    settings.description = descriptor.description.clone();
    settings.enable = descriptor.enable;
    settings.stop_when_full = descriptor.stop_when_full;
    Ok(settings)
}

pub fn create_trend_log_from_initial_values(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    buffer_size: u32,
    histories: Vec<BacnetHistoryBinding>,
    folder_id: Option<String>,
) -> Result<(BacnetObjectId, BacnetTrendLogCreatorInitialValues), BacnetCreatorInitialValueError> {
    let initial_values = decode_trend_log_creator_initial_values(object_id, encoded)?;
    let descriptor =
        initial_values.history_export_descriptor(object_id, buffer_size, histories, folder_id)?;
    let created =
        create_trend_log_object_at_instance(device, policy, descriptor, Some(object_id.instance))
            .map_err(BacnetCreatorInitialValueError::Lifecycle)?;
    Ok((created, initial_values))
}

#[derive(Clone, Debug)]
pub struct BacnetStationCreatorContext {
    /// Station-resolved bindings. Never populate these from peer initial values.
    pub component_binding: Option<BacnetServerComponentBinding>,
    pub schedule_binding: Option<crate::bacnet_server_resources::BacnetScheduleBinding>,
    pub history_bindings: Vec<BacnetHistoryBinding>,
    pub history_buffer_size: u32,
    pub folder_id: Option<String>,
}

/// Single Station-owned CreateObject Creator dispatch. Only Creator kinds with
/// typed initial-value decoders are admitted; unsupported kinds fail closed
/// instead of creating a partially initialized BACnet object.
pub fn decode_station_object_create_plan(
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    context: BacnetStationCreatorContext,
) -> Result<BacnetStationObjectCreatePlan, BacnetCreatorInitialValueError> {
    match object_id.object_type {
        6 => Ok(BacnetStationObjectCreatePlan::Calendar(
            decode_calendar_creator_initial_values(
                object_id,
                encoded,
                context
                    .component_binding
                    .ok_or(BacnetCreatorInitialValueError::InvalidEventDescriptor)?,
                context.folder_id,
            )?,
        )),
        15 => Ok(BacnetStationObjectCreatePlan::NotificationClass(
            decode_notification_class_creator_initial_values(
                object_id,
                encoded,
                context
                    .component_binding
                    .ok_or(BacnetCreatorInitialValueError::InvalidEventDescriptor)?,
                context.folder_id,
            )?,
        )),
        9 => Ok(BacnetStationObjectCreatePlan::EventEnrollment(
            decode_event_enrollment_initial_values(
                object_id,
                encoded,
                context
                    .component_binding
                    .ok_or(BacnetCreatorInitialValueError::InvalidEventDescriptor)?,
                context.folder_id,
            )?,
        )),
        17 => Ok(BacnetStationObjectCreatePlan::Schedule(Box::new(
            decode_schedule_creator_initial_values(
                object_id,
                encoded,
                context
                    .schedule_binding
                    .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                context.folder_id,
            )?,
        ))),
        20 => {
            let settings = decode_trend_log_creator_initial_values(object_id, encoded)?;
            let descriptor = settings.history_export_descriptor(
                object_id,
                context.history_buffer_size,
                context.history_bindings,
                context.folder_id,
            )?;
            Ok(BacnetStationObjectCreatePlan::TrendLog(descriptor))
        }
        _ => Err(BacnetCreatorInitialValueError::UnsupportedCreator),
    }
}

pub fn create_station_object_from_initial_values(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    object_id: BacnetObjectId,
    encoded: &[(u32, Vec<u8>)],
    context: BacnetStationCreatorContext,
) -> Result<BacnetObjectId, BacnetCreatorInitialValueError> {
    let plan = decode_station_object_create_plan(object_id, encoded, context)?;
    plan.apply(device, policy, Some(object_id.instance))
        .map_err(BacnetCreatorInitialValueError::Lifecycle)
}

#[cfg(test)]
mod trend_log_creator_kind_tests {
    use super::*;

    #[test]
    fn trend_log_object_identifier_preserves_single_and_multiple_kinds() {
        assert_eq!(
            trend_log_kind_for_object_type(20),
            Ok(BacnetTrendLogKind::TrendLog)
        );
        assert_eq!(
            trend_log_kind_for_object_type(27),
            Ok(BacnetTrendLogKind::TrendLogMultiple)
        );
        assert_eq!(
            trend_log_kind_for_object_type(8),
            Err(BacnetCreatorInitialValueError::UnsupportedCreator)
        );
    }
}

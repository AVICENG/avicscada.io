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
use crate::bacnet_server_contract::{BacnetObjectId, BacnetServerComponentBinding, BacnetServerDevice};
use crate::bacnet_server_events::{
    BacnetEventBitStringValue, BacnetEventCharacterStringValue,
    BacnetEventDeviceObjectPropertyReference, BacnetEventEnrollmentDescriptor,
    BacnetEventParameters, BacnetEventPropertyState, BacnetEventPropertyStateValue,
    BacnetEventPropertyReference, BacnetEventType, BacnetNotifyType,
};
use crate::bacnet_server_object_lifecycle::{
    creator_property_contract, create_event_enrollment_object_at_instance,
    create_schedule_object_at_instance, BacnetObjectLifecycleError, BacnetObjectLifecyclePolicy,
    BacnetScheduleCreateSpec,
};
use crate::bacnet_server_resources::BacnetScheduleDataType;
use crate::bacnet_server_calendar::{BacnetCalendarDate, BacnetCalendarEntry};
use crate::bacnet_server_schedule::{
    BacnetScheduleProgram, BacnetScheduleTime, BacnetScheduleWireDailyProgram,
    BacnetScheduleWireException, BacnetScheduleWireProgram, BacnetScheduleWireTimeValue,
    BacnetScheduleWireWeeklyProgram, ScheduleDailyProgram, ScheduleDate, ScheduleDateRange,
    ScheduleException, ScheduleExceptionDate, ScheduleObjectPropertyReference,
    ScheduleTimeValue, ScheduleValue, ScheduleValueType,
    infer_niagara_schedule_value_type_with_reference_lookup,
};
use std::collections::BTreeMap;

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
    fn from(value: BacnetCreatorDecodeError) -> Self { Self::Decode(value) }
}

impl From<BacnetObjectLifecycleError> for BacnetCreatorInitialValueError {
    fn from(value: BacnetObjectLifecycleError) -> Self { Self::Lifecycle(value) }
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
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => primitive_u32(&children[0]),
        _ => None,
    }
}

fn decode_unsigned(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || bytes.len() > 4 { return None; }
    Some(bytes.iter().fold(0u32, |value, byte| (value << 8) | u32::from(*byte)))
}

fn property_u32(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<Option<u32>, BacnetCreatorInitialValueError> {
    let Some(values) = property_values(encoded, property_id)? else { return Ok(None); };
    if values.len() != 1 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
    let value = match &values[0] {
        Value::Unsigned(value) => u32::try_from(*value).ok(),
        Value::Enumerated(value) => Some(*value),
        _ => None,
    }.ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(Some(value))
}

fn property_bool(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<Option<bool>, BacnetCreatorInitialValueError> {
    let Some(values) = property_values(encoded, property_id)? else { return Ok(None); };
    if values.len() != 1 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
    match &values[0] {
        Value::Boolean(value) => Ok(Some(*value)),
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn property_string(
    encoded: &[(u32, Vec<u8>)],
    property_id: u32,
) -> Result<Option<String>, BacnetCreatorInitialValueError> {
    let Some(values) = property_values(encoded, property_id)? else { return Ok(None); };
    if values.len() != 1 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
    match &values[0] {
        Value::CharacterString { encoding, bytes } =>
            decode_bacnet_character_string(*encoding, bytes).map(Some),
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn decode_bacnet_character_string(
    encoding: u8,
    bytes: &[u8],
) -> Result<String, BacnetCreatorInitialValueError> {
    match encoding {
        0 if bytes.iter().all(|byte| *byte < 0x80) =>
            String::from_utf8(bytes.to_vec()).map_err(|_| BacnetCreatorInitialValueError::InvalidCharacterEncoding),
        5 => Ok(bytes.iter().map(|byte| char::from(*byte)).collect()),
        4 if bytes.len() % 2 == 0 => {
            let units = bytes.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect::<Vec<_>>();
            String::from_utf16(&units).map_err(|_| BacnetCreatorInitialValueError::InvalidCharacterEncoding)
        }
        3 if bytes.len() % 4 == 0 => {
            let mut output = String::new();
            for chunk in bytes.chunks_exact(4) {
                let codepoint = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                output.push(char::from_u32(codepoint).ok_or(BacnetCreatorInitialValueError::InvalidCharacterEncoding)?);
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
    let Some(values) = property_values(encoded, property_id)? else { return Ok(None); };
    if values.len() != 1 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
    match &values[0] {
        Value::BitString { unused_bits, bytes } if *unused_bits == 5 && bytes.len() == 1 => {
            if bytes.is_empty() && *unused_bits != 0 {
                return Err(BacnetCreatorInitialValueError::InvalidPropertyValue);
            }
            let mask = bytes.first().copied().unwrap_or(0);
            if mask & 0x1f != 0 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
            Ok(Some(mask >> 5))
        }
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn find_context(node: &BacnetCreatorNode, tag: u32) -> Option<&BacnetCreatorNode> {
    let BacnetCreatorNode::Constructed { children, .. } = node else { return None; };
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
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 1 =>
            match bytes[0] { 0 => Some(false), 1 => Some(true), _ => None },
        _ => None,
    }
}

fn node_real(node: &BacnetCreatorNode) -> Option<f64> {
    match node {
        BacnetCreatorNode::Value(Value::Real(value)) => Some(f64::from(*value)),
        BacnetCreatorNode::Value(Value::Double(value)) if value.is_finite() => Some(*value),
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 =>
            Some(f64::from(f32::from_be_bytes(bytes.as_slice().try_into().ok()?))),
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 8 =>
            Some(f64::from_be_bytes(bytes.as_slice().try_into().ok()?)),
        _ => None,
    }.filter(|value| value.is_finite())
}

fn collect_context_primitives(node: &BacnetCreatorNode, output: &mut Vec<(u32, Vec<u8>)>) {
    match node {
        BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, bytes }) =>
            output.push((*tag_number, bytes.clone())),
        BacnetCreatorNode::Constructed { children, .. } => {
            for child in children { collect_context_primitives(child, output); }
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
    for (tag, bytes) in fields {
        match tag {
            0 if bytes.len() == 4 => {
                let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                object = Some(BacnetObjectId {
                    object_type: (id >> 22) as u16,
                    instance: id & 0x003f_ffff,
                });
            }
            1 => property = decode_unsigned(&bytes),
            2 => array_index = decode_unsigned(&bytes),
            3 if bytes.len() == 4 => {
                let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                device_instance = Some(id & 0x003f_ffff);
            }
            _ => {}
        }
    }
    let reference = BacnetEventDeviceObjectPropertyReference {
        object: object.ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
        property_identifier: property.ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
        array_index,
        device_instance,
    };
    if reference.object.instance > 4_194_302
        || reference.object.object_type > 1_023
        || reference.property_identifier > 4_194_303
        || reference.device_instance.is_some_and(|value| value > 4_194_302)
    {
        return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
    }
    Ok(reference)
}

fn node_unsigned_list(node: &BacnetCreatorNode) -> Result<Vec<u32>, BacnetCreatorInitialValueError> {
    fn visit(node: &BacnetCreatorNode, output: &mut Vec<u32>) -> Result<(), BacnetCreatorInitialValueError> {
        match node {
            BacnetCreatorNode::Value(Value::Unsigned(value)) =>
                output.push(u32::try_from(*value).map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?),
            BacnetCreatorNode::Value(Value::Enumerated(value)) => output.push(*value),
            BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) => output.push(decode_unsigned(bytes).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?),
            BacnetCreatorNode::Constructed { children, .. } => {
                for child in children { visit(child, output)?; }
            }
            _ => {}
        }
        Ok(())
    }
    let mut values = Vec::new();
    visit(node, &mut values)?;
    if values.len() > 256 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
    Ok(values)
}

fn node_bitstring(node: &BacnetCreatorNode) -> Result<BacnetEventBitStringValue, BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::BitString { unused_bits, bytes }) if *unused_bits <= 7 && bytes.len() <= 32 =>
            Ok(BacnetEventBitStringValue { unused_bits: *unused_bits, bytes: bytes.clone() }),
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if !bytes.is_empty() && bytes.len() <= 33 && bytes[0] <= 7 =>
            Ok(BacnetEventBitStringValue { unused_bits: bytes[0], bytes: bytes[1..].to_vec() }),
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
            let reference = field(1).ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
            BacnetEventParameters::CommandFailure {
                time_delay_seconds: delay,
                feedback_property_reference: decode_object_property_reference(reference)?,
            }
        }
        (BacnetEventType::ChangeOfLifeSafety, 8) => {
            let life = field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let alarm = field(2).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let mode = field(3).ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
            BacnetEventParameters::ChangeOfLifeSafety {
                time_delay_seconds: delay,
                list_of_life_safety_alarm_values: node_unsigned_list(life)?,
                list_of_alarm_values: node_unsigned_list(alarm)?,
                mode_property_reference: decode_object_property_reference(mode)?,
            }
        }
        (BacnetEventType::BufferReady, 10) => {
            BacnetEventParameters::BufferReady {
                notification_threshold: field(0).and_then(node_unsigned)
                    .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                previous_notification_count: field(1).and_then(node_unsigned)
                    .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            }
        }
        (BacnetEventType::UnsignedRange, 11) => {
            BacnetEventParameters::UnsignedRange {
                time_delay_seconds: delay,
                low_limit: field(1).and_then(node_unsigned).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                high_limit: field(2).and_then(node_unsigned).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            }
        }
        (BacnetEventType::OutOfRange, 5) => {
            BacnetEventParameters::OutOfRange {
                time_delay_seconds: delay,
                low_limit: field(1).and_then(node_real).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                high_limit: field(2).and_then(node_real).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                deadband: field(3).and_then(node_real).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            }
        }
        (BacnetEventType::ChangeOfValue, 2) => {
            let criteria = field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let criteria = match criteria {
                BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => &children[0],
                other => other,
            };
            match criteria {
                BacnetCreatorNode::Constructed { tag_number: 0, children } => {
                    let increment = children.iter().find_map(node_real)
                        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
                    BacnetEventParameters::ChangeOfValue { time_delay_seconds: delay, increment }
                }
                BacnetCreatorNode::Constructed { tag_number: 1, children } => {
                    let mask = children.first().ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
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
                        BacnetCreatorNode::Constructed { tag_number, children } =>
                            (*tag_number, children.first().ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?),
                        BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, .. }) => (*tag_number, state),
                        _ => continue,
                    };
                    let value = match choice {
                        0 => BacnetEventPropertyStateValue::Boolean(
                            node_bool(value_node).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?
                        ),
                        11 => BacnetEventPropertyStateValue::Unsigned(
                            u64::from(node_unsigned(value_node).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?)
                        ),
                        _ => BacnetEventPropertyStateValue::Enumerated(
                            node_unsigned(value_node).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?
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
        (BacnetEventType::ChangeOfStatusFlags, 18) => {
            BacnetEventParameters::ChangeOfStatusFlags {
                time_delay_seconds: delay,
                selected_flags: node_bitstring(field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?)?,
            }
        }
        (BacnetEventType::ChangeOfBitstring, 0) => {
            let bitmask = node_bitstring(field(1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?)?;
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
            let reference = field(1).ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
            BacnetEventParameters::FloatingLimitSetpoint {
                time_delay_seconds: delay,
                setpoint_reference: decode_object_property_reference(reference)?,
                low_diff_limit: field(2).and_then(node_real).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                high_diff_limit: field(3).and_then(node_real).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                deadband: field(4).and_then(node_real).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
            }
        }
        _ => return Err(BacnetCreatorInitialValueError::UnsupportedEventParameter),
    };
    result.validate_for(event_type).map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(result)
}

fn collect_character_strings(
    node: &BacnetCreatorNode,
    output: &mut Vec<BacnetEventCharacterStringValue>,
) -> Result<(), BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::CharacterString { encoding, bytes }) => {
            output.push(BacnetEventCharacterStringValue { encoding: *encoding, bytes: bytes.clone() });
        }
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if !bytes.is_empty() => {
            output.push(BacnetEventCharacterStringValue { encoding: bytes[0], bytes: bytes[1..].to_vec() });
        }
        BacnetCreatorNode::Constructed { children, .. } => {
            for child in children { collect_character_strings(child, output)?; }
        }
        _ => {}
    }
    if output.len() > 256 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
    Ok(())
}


fn collect_bitstrings(
    node: &BacnetCreatorNode,
    output: &mut Vec<BacnetEventBitStringValue>,
) -> Result<(), BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::BitString { .. })
        | BacnetCreatorNode::Value(Value::ContextPrimitive { .. }) => output.push(node_bitstring(node)?),
        BacnetCreatorNode::Constructed { children, .. } => {
            for child in children { collect_bitstrings(child, output)?; }
        }
        _ => {}
    }
    if output.len() > 256 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
    Ok(())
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
    let contract = creator_property_contract(9).ok_or(BacnetCreatorInitialValueError::UnsupportedCreator)?;
    let properties = decode_creator_initial_properties(
        encoded,
        contract.supported_properties,
        &[78, 17, 72, 83, 37],
    )?;

    let object_name = property_string(encoded, 77)?
        .unwrap_or_else(|| format!("EventEnrollment_{}", object_id.instance));
    let description = property_string(encoded, 28)?.unwrap_or_default();
    let monitored_reference_node = properties.get(&78)
        .ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
    let monitored_reference = decode_object_property_reference(monitored_reference_node)?;
    if monitored_reference.device_instance.is_some() {
        return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
    }
    let notification_class_instance = property_u32(encoded, 17)?
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    if notification_class_instance > 4_194_302 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectIdentifier);
    }
    let notify_type = decode_notify_type(property_u32(encoded, 72)?
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?)?;
    let event_type = decode_event_type(property_u32(encoded, 37)?
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?)?;
    let parameters = properties.get(&83).ok_or(BacnetCreatorInitialValueError::UnsupportedEventParameter)?;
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
        notification_class: BacnetObjectId { object_type: 15, instance: notification_class_instance },
        notify_type,
        event_detection_enable,
        event_enable_mask,
        folder_id,
        revision: 1,
    };
    descriptor.validate().map_err(|_| BacnetCreatorInitialValueError::InvalidEventDescriptor)?;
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
    let descriptor = decode_event_enrollment_initial_values(object_id, encoded, component, folder_id)?;
    create_event_enrollment_object_at_instance(device, policy, descriptor, Some(object_id.instance))
        .map_err(BacnetCreatorInitialValueError::Lifecycle)
}



fn schedule_node_date(node: &BacnetCreatorNode) -> Result<ScheduleDate, BacnetCreatorInitialValueError> {
    let bytes = match node {
        BacnetCreatorNode::Value(Value::Date(date)) => *date,
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 =>
            [bytes[0], bytes[1], bytes[2], bytes[3]],
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 =>
            return schedule_node_date(&children[0]),
        _ => return Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    };
    if bytes == [u8::MAX; 4] {
        return Ok(ScheduleDate { year: 2155, month: u8::MAX, day: u8::MAX });
    }
    let date = ScheduleDate {
        year: 1900 + u16::from(bytes[0]),
        month: bytes[1],
        day: bytes[2],
    };
    date.validate().map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(date)
}

fn schedule_node_calendar_date(node: &BacnetCreatorNode) -> Result<BacnetCalendarDate, BacnetCreatorInitialValueError> {
    let bytes = match node {
        BacnetCreatorNode::Value(Value::Date(date)) => *date,
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 =>
            [bytes[0], bytes[1], bytes[2], bytes[3]],
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 =>
            return schedule_node_calendar_date(&children[0]),
        _ => return Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    };
    let date = BacnetCalendarDate {
        year: bytes[0], month: bytes[1], day: bytes[2], weekday: bytes[3],
    };
    date.validate().map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(date)
}

fn schedule_node_time(node: &BacnetCreatorNode) -> Result<BacnetScheduleTime, BacnetCreatorInitialValueError> {
    let bytes = match node {
        BacnetCreatorNode::Value(Value::Time(time)) => *time,
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 =>
            [bytes[0], bytes[1], bytes[2], bytes[3]],
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 =>
            return schedule_node_time(&children[0]),
        _ => return Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    };
    let time = BacnetScheduleTime {
        hour: bytes[0], minute: bytes[1], second: bytes[2], hundredths: bytes[3],
        unspecified: bytes == [u8::MAX; 4],
    };
    time.validate().map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(time)
}

fn schedule_node_value(node: &BacnetCreatorNode) -> Result<ScheduleValue, BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::Null) => Ok(ScheduleValue::Null),
        BacnetCreatorNode::Value(Value::Boolean(value)) => Ok(ScheduleValue::Boolean(*value)),
        BacnetCreatorNode::Value(Value::Unsigned(value)) =>
            Ok(ScheduleValue::Unsigned(u32::try_from(*value).map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?)),
        BacnetCreatorNode::Value(Value::Signed(value)) =>
            Ok(ScheduleValue::Signed(i32::try_from(*value).map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?)),
        BacnetCreatorNode::Value(Value::Real(value)) if value.is_finite() => Ok(ScheduleValue::Real(f64::from(*value))),
        BacnetCreatorNode::Value(Value::Double(value)) if value.is_finite() => Ok(ScheduleValue::Real(*value)),
        BacnetCreatorNode::Value(Value::Enumerated(value)) => Ok(ScheduleValue::Enumerated(*value)),
        BacnetCreatorNode::Value(Value::CharacterString { encoding, bytes }) =>
            Ok(ScheduleValue::String(decode_bacnet_character_string(*encoding, bytes)?)),
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 =>
            schedule_node_value(&children[0]),
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn schedule_find_time_value(node: &BacnetCreatorNode) -> Option<(BacnetScheduleTime, ScheduleValue)> {
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        let time_node = find_context(node, 0).or_else(|| children.iter().find(|child| {
            matches!(child, BacnetCreatorNode::Value(Value::Time(_)))
        }))?;
        let value_node = find_context(node, 1).or_else(|| children.iter().find(|child| {
            !matches!(child, BacnetCreatorNode::Value(Value::Time(_)))
                && schedule_node_value(child).is_ok()
        }))?;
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
    if let Some((time, value)) = schedule_find_time_value(node) {
        output.push(BacnetScheduleWireTimeValue { time, value });
        if output.len() > 48 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
        return Ok(());
    }
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        for child in children { schedule_collect_time_values(child, output)?; }
    }
    Ok(())
}

fn schedule_daily_program(node: &BacnetCreatorNode) -> Result<BacnetScheduleWireDailyProgram, BacnetCreatorInitialValueError> {
    let mut entries = Vec::new();
    schedule_collect_time_values(node, &mut entries)?;
    Ok(BacnetScheduleWireDailyProgram { entries })
}

fn schedule_find_weekly_days<'a>(node: &'a BacnetCreatorNode) -> Option<&'a [BacnetCreatorNode]> {
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        if children.len() == 7 && children.iter().all(|child| matches!(child, BacnetCreatorNode::Constructed { .. })) {
            return Some(children);
        }
        if children.len() == 1 {
            return schedule_find_weekly_days(&children[0]);
        }
    }
    None
}

fn schedule_date_range(node: &BacnetCreatorNode) -> Result<ScheduleDateRange, BacnetCreatorInitialValueError> {
    let start = find_context(node, 0).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let end = find_context(node, 1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(ScheduleDateRange {
        start: schedule_node_date(start)?,
        end: schedule_node_date(end)?,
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
            0 if bytes.len() == 4 => {
                object_count += 1;
                let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                object = Some(((id >> 22) as u16, id & 0x003f_ffff));
            }
            1 => { property_count += 1; property = decode_unsigned(&bytes); }
            2 => { array_count += 1; array_index = decode_unsigned(&bytes); }
            3 => has_device = true,
            _ => {}
        }
    }
    if object_count != 1 || property_count != 1 || array_count > 1 {
        return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference);
    }
    if has_device { return Err(BacnetCreatorInitialValueError::InvalidObjectPropertyReference); }
    let (object_type, object_instance) = object.ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?;
    let reference = ScheduleObjectPropertyReference {
        object_type, object_instance,
        property_id: property.ok_or(BacnetCreatorInitialValueError::InvalidObjectPropertyReference)?,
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
            let has_property = children.iter().any(|child| matches!(
                child, BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 1, .. })
            ));
            has_object && has_property
        }
        _ => false,
    };
    if direct_reference {
        output.push(schedule_object_property_reference(node)?);
        if output.len() > 256 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
        return Ok(());
    }
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        for child in children { schedule_collect_references(child, output)?; }
    }
    Ok(())
}

fn schedule_find_object_identifier(node: &BacnetCreatorNode) -> Option<(u16, u32)> {
    match node {
        BacnetCreatorNode::Value(Value::ObjectIdentifier { object_type, instance }) =>
            Some((*object_type, *instance)),
        BacnetCreatorNode::Value(Value::ContextPrimitive { bytes, .. }) if bytes.len() == 4 => {
            let id = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            Some(((id >> 22) as u16, id & 0x003f_ffff))
        }
        BacnetCreatorNode::Constructed { children, .. } =>
            children.iter().find_map(schedule_find_object_identifier),
        _ => None,
    }
}

fn schedule_decode_calendar_entry(node: &BacnetCreatorNode) -> Result<BacnetCalendarEntry, BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Value(Value::Date(_))
        | BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 0, .. }) =>
            Ok(BacnetCalendarEntry::Date { date: schedule_node_calendar_date(node)? }),
        BacnetCreatorNode::Constructed { tag_number: 0, children } => {
            let date = children.first().ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            Ok(BacnetCalendarEntry::Date { date: schedule_node_calendar_date(date)? })
        }
        BacnetCreatorNode::Constructed { tag_number: 1, .. } => {
            let range = schedule_date_range(node)?;
            let start = BacnetCalendarDate {
                year: u8::try_from(range.start.year.saturating_sub(1900)).map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                month: range.start.month, day: range.start.day, weekday: u8::MAX,
            };
            let end = BacnetCalendarDate {
                year: u8::try_from(range.end.year.saturating_sub(1900)).map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?,
                month: range.end.month, day: range.end.day, weekday: u8::MAX,
            };
            Ok(BacnetCalendarEntry::DateRange { start, end })
        }
        BacnetCreatorNode::Constructed { tag_number: 2, .. } => {
            let month = find_context(node, 0).and_then(node_unsigned).and_then(|v| u8::try_from(v).ok())
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let week = find_context(node, 1).and_then(node_unsigned).and_then(|v| u8::try_from(v).ok())
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            let weekday = find_context(node, 2).and_then(node_unsigned).and_then(|v| u8::try_from(v).ok())
                .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            Ok(BacnetCalendarEntry::WeekNDay { month, week, weekday })
        }
        _ => Err(BacnetCreatorInitialValueError::InvalidPropertyValue),
    }
}

fn schedule_decode_exception_date(node: &BacnetCreatorNode) -> Result<ScheduleExceptionDate, BacnetCreatorInitialValueError> {
    match node {
        BacnetCreatorNode::Constructed { tag_number: 0, children } => {
            let entry = children.first().ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
            Ok(ScheduleExceptionDate::CalendarEntry {
                entry: schedule_decode_calendar_entry(entry)?,
            })
        }
        BacnetCreatorNode::Constructed { tag_number: 2, .. } =>
            Ok(ScheduleExceptionDate::DateRange { range: schedule_date_range(node)? }),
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
    let period = find_context(node, 0).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let period_choices: Vec<&BacnetCreatorNode> = match period {
        BacnetCreatorNode::Constructed { children, .. } if children.len() > 1 => children.iter().collect(),
        BacnetCreatorNode::Constructed { children, .. } if children.len() == 1 => vec![&children[0]],
        _ => vec![period],
    };
    let dates = period_choices.iter().map(|choice| schedule_decode_exception_date(choice))
        .collect::<Result<Vec<_>, _>>()?;
    let daily = find_context(node, 1).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let daily_program = schedule_daily_program(daily)?;
    let event_priority = find_context(node, 2).and_then(node_unsigned)
        .and_then(|value| u8::try_from(value).ok())
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    Ok(BacnetScheduleWireException { dates, daily_program, event_priority })
}

fn schedule_collect_exceptions(
    node: &BacnetCreatorNode,
    output: &mut Vec<BacnetScheduleWireException>,
) -> Result<(), BacnetCreatorInitialValueError> {
    if find_context(node, 0).is_some() && find_context(node, 1).is_some() && find_context(node, 2).is_some() {
        output.push(schedule_decode_exception(node)?);
        if output.len() > 256 { return Err(BacnetCreatorInitialValueError::InvalidPropertyValue); }
        return Ok(());
    }
    if let BacnetCreatorNode::Constructed { children, .. } = node {
        for child in children { schedule_collect_exceptions(child, output)?; }
    }
    Ok(())
}

fn schedule_property_value(
    properties: &BTreeMap<u32, BacnetCreatorNode>,
    property_id: u32,
) -> Result<ScheduleValue, BacnetCreatorInitialValueError> {
    let node = properties.get(&property_id).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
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
    let contract = creator_property_contract(17).ok_or(BacnetCreatorInitialValueError::UnsupportedCreator)?;
    let properties = decode_creator_initial_properties(
        encoded,
        contract.supported_properties,
        &[32, 123, 54, 88, 174],
    )?;

    let decoded_for_inference = encoded.iter()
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
            crate::bacnet_niagara_property_catalog::niagara_property_asn_type(object_type, property_id)
                .and_then(|value| u32::try_from(value).ok())
        },
    ).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;

    let effective_period = schedule_date_range(
        properties.get(&32).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?
    )?;
    let weekly_node = properties.get(&123).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let days = schedule_find_weekly_days(weekly_node).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let mut weekly_days = Vec::with_capacity(7);
    for day in days {
        weekly_days.push(schedule_daily_program(day)?);
    }
    let weekly_schedule = BacnetScheduleWireWeeklyProgram {
        days: weekly_days.try_into().map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?,
    };

    let mut references = Vec::new();
    schedule_collect_references(
        properties.get(&54).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        &mut references,
    )?;
    let mut exceptions = Vec::new();
    if let Some(node) = properties.get(&38) {
        schedule_collect_exceptions(node, &mut exceptions)?;
    }
    let schedule_default = schedule_property_value(&properties, 174)?;
    let present_value = properties.get(&85).map(schedule_node_value)
        .transpose()?.unwrap_or(ScheduleValue::Null);
    let out_of_service = match properties.get(&81) {
        Some(node) => node_bool(node).ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?,
        None => false,
    };
    let priority_for_writing = property_u32(encoded, 88)?
        .and_then(|value| u8::try_from(value).ok())
        .ok_or(BacnetCreatorInitialValueError::InvalidPropertyValue)?;
    let calendar_reference = exceptions.iter().flat_map(|exception| exception.dates.iter())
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
    wire_program.validate().map_err(|_| BacnetCreatorInitialValueError::InvalidPropertyValue)?;

    let object_name = property_string(encoded, 77)?
        .unwrap_or_else(|| format!("schedule_{}", object_id.instance));
    let description = property_string(encoded, 28)?.unwrap_or_default();
    let program = (|| {
        let weekly_schedule = wire_program.weekly_schedule.exact_minute_projection(value_type).ok()?;
        let mut exception_schedule = Vec::with_capacity(wire_program.exception_schedule.len());
        for exception in &wire_program.exception_schedule {
            let daily_program = exception.daily_program.exact_minute_projection(value_type).ok()?;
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
            list_of_object_property_references: wire_program.list_of_object_property_references.clone(),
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

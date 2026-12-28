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
    BacnetObjectLifecycleError, BacnetObjectLifecyclePolicy,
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


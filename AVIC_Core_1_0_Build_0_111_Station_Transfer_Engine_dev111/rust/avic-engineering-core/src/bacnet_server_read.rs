//! Rust-owned BACnet ReadProperty projection for Niagara Server exports.
//!
//! Niagara's BACnet server object handler resolves a BACnet Object/Property
//! against the server export table. AVIC keeps that resolution in Rust; the
//! C Worker receives only a validated response value to encode as an APDU.
//! This module intentionally exposes only properties backed by the current
//! Station model. It never fabricates values for unsupported properties.

use crate::bacnet_server_calendar::BacnetCalendarEntry;
use crate::bacnet_server_contract::{
    BacnetExportObject, BacnetObjectId, BacnetServerDevice, BacnetServerValue,
};
use serde::{Deserialize, Serialize};

pub const PROP_ARCHIVE: u32 = 13;
pub const PROP_DESCRIPTION: u32 = 28;
pub const PROP_DATE_LIST: u32 = 23;
pub const PROP_FILE_ACCESS_METHOD: u32 = 41;
pub const PROP_FILE_SIZE: u32 = 42;
pub const PROP_FILE_TYPE: u32 = 43;
pub const PROP_MODIFICATION_DATE: u32 = 71;
pub const PROP_READ_ONLY: u32 = 99;
pub const PROP_PROPERTY_LIST: u32 = 371;
pub const PROP_ALL: u32 = 8;
pub const PROP_OPTIONAL: u32 = 80;
pub const PROP_REQUIRED: u32 = 105;
pub const PROP_EFFECTIVE_PERIOD: u32 = 32;
pub const PROP_EXCEPTION_SCHEDULE: u32 = 38;
pub const PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES: u32 = 54;
pub const PROP_FIRMWARE_REVISION: u32 = 44;
pub const PROP_MAX_APDU_LENGTH_ACCEPTED: u32 = 62;
pub const PROP_MODEL_NAME: u32 = 70;
pub const PROP_OBJECT_IDENTIFIER: u32 = 75;
pub const PROP_OBJECT_LIST: u32 = 76;
pub const PROP_OBJECT_NAME: u32 = 77;
pub const PROP_OBJECT_TYPE: u32 = 79;
pub const PROP_OUT_OF_SERVICE: u32 = 81;
pub const PROP_PRESENT_VALUE: u32 = 85;
pub const PROP_PRIORITY_ARRAY: u32 = 87;
pub const PROP_RELINQUISH_DEFAULT: u32 = 104;
pub const PROP_SEGMENTATION_SUPPORTED: u32 = 107;
pub const PROP_STATUS_FLAGS: u32 = 111;
pub const PROP_APPLICATION_SOFTWARE_VERSION: u32 = 110;
pub const PROP_UNITS: u32 = 117;
pub const PROP_VENDOR_IDENTIFIER: u32 = 120;
pub const PROP_VENDOR_NAME: u32 = 121;
pub const PROP_PROTOCOL_REVISION: u32 = 139;
pub const PROP_PRIORITY_FOR_WRITING: u32 = 88;
pub const PROP_RELIABILITY: u32 = 103;
pub const PROP_WEEKLY_SCHEDULE: u32 = 123;
pub const PROP_SCHEDULE_DEFAULT: u32 = 174;
pub const PROP_EVENT_STATE: u32 = 36;
pub const PROP_LOG_BUFFER: u32 = 131;
pub const PROP_ENABLE: u32 = 133;
pub const PROP_LOG_INTERVAL: u32 = 134;
pub const PROP_STOP_WHEN_FULL: u32 = 144;
pub const PROP_BUFFER_SIZE: u32 = 126;
pub const PROP_RECORD_COUNT: u32 = 141;
pub const PROP_TOTAL_RECORD_COUNT: u32 = 145;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetReadPropertyRequest {
    pub object: BacnetObjectId,
    pub property_id: u32,
    /// BACnet array index is one-based; index zero requests array length.
    pub array_index: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetReadPropertyValue {
    Null,
    Boolean(bool),
    Unsigned(u32),
    Signed(i32),
    Real(f64),
    CharacterString(String),
    Enumerated(u32),
    ObjectIdentifier(BacnetObjectId),
    BitString([bool; 4]),
    Array(Vec<BacnetReadPropertyValue>),
    /// BACnet Schedule's seven-day WeeklySchedule CHOICE. Kept distinct from
    /// ordinary BACnet arrays so a seven-element array cannot be misdetected.
    WeeklySchedule(Vec<Vec<BacnetReadPropertyValue>>),
    /// Typed BACnet CalendarEntry CHOICE for the APDU value codec.
    CalendarEntry(BacnetCalendarEntry),
    DateTime {
        date: crate::bacnet_server_calendar::BacnetCalendarDate,
        time: crate::bacnet_server_calendar::BacnetTime,
    },
    ScheduleValue(crate::bacnet_server_schedule::ScheduleValue),
    ScheduleTimeValue(crate::bacnet_server_schedule::ScheduleTimeValue),
    ScheduleWireTimeValue(crate::bacnet_server_schedule::BacnetScheduleWireTimeValue),
    ScheduleException(crate::bacnet_server_schedule::ScheduleException),
    ScheduleWireException(crate::bacnet_server_schedule::BacnetScheduleWireException),
    ScheduleDateRange(crate::bacnet_server_schedule::ScheduleDateRange),
    ScheduleObjectPropertyReference(crate::bacnet_server_schedule::ScheduleObjectPropertyReference),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetReadPropertyAck {
    pub object: BacnetObjectId,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub value: BacnetReadPropertyValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetReadPropertyError {
    InvalidDeviceObject,
    UnknownObject,
    UnknownProperty,
    PropertyNotSupported,
    InvalidArrayIndex,
    NonFiniteValue,
    ValueOutOfRange,
}

fn server_value(
    value: &BacnetServerValue,
) -> Result<BacnetReadPropertyValue, BacnetReadPropertyError> {
    Ok(match value {
        BacnetServerValue::Null => BacnetReadPropertyValue::Null,
        BacnetServerValue::Boolean(value) => BacnetReadPropertyValue::Boolean(*value),
        BacnetServerValue::Unsigned(value) => BacnetReadPropertyValue::Unsigned(*value),
        BacnetServerValue::Signed(value) => BacnetReadPropertyValue::Signed(*value),
        BacnetServerValue::Real(value) if value.is_finite() => {
            BacnetReadPropertyValue::Real(*value)
        }
        BacnetServerValue::Real(_) => return Err(BacnetReadPropertyError::NonFiniteValue),
        BacnetServerValue::Text(value) => BacnetReadPropertyValue::CharacterString(value.clone()),
    })
}

fn array_element(
    values: Vec<BacnetReadPropertyValue>,
    array_index: Option<u32>,
) -> Result<BacnetReadPropertyValue, BacnetReadPropertyError> {
    let Some(index) = array_index else {
        return Ok(BacnetReadPropertyValue::Array(values));
    };
    if index == 0 {
        return Ok(BacnetReadPropertyValue::Unsigned(values.len() as u32));
    }
    values
        .get((index - 1) as usize)
        .cloned()
        .ok_or(BacnetReadPropertyError::InvalidArrayIndex)
}

fn read_device_property(
    device: &BacnetServerDevice,
    request: BacnetReadPropertyRequest,
) -> Result<BacnetReadPropertyValue, BacnetReadPropertyError> {
    let object = BacnetObjectId {
        object_type: 8,
        instance: device.device_instance,
    };
    match request.property_id {
        PROP_OBJECT_IDENTIFIER => Ok(BacnetReadPropertyValue::ObjectIdentifier(object)),
        PROP_OBJECT_NAME => Ok(BacnetReadPropertyValue::CharacterString(
            device.object_name.clone(),
        )),
        PROP_OBJECT_TYPE => Ok(BacnetReadPropertyValue::Enumerated(8)),
        PROP_OBJECT_LIST => array_element(
            device
                .object_list()
                .into_iter()
                .map(BacnetReadPropertyValue::ObjectIdentifier)
                .collect(),
            request.array_index,
        ),
        PROP_VENDOR_IDENTIFIER => Ok(BacnetReadPropertyValue::Unsigned(u32::from(
            device.vendor_identifier,
        ))),
        PROP_VENDOR_NAME => Ok(BacnetReadPropertyValue::CharacterString(
            device.vendor_name.clone(),
        )),
        PROP_MODEL_NAME => Ok(BacnetReadPropertyValue::CharacterString(
            device.model_name.clone(),
        )),
        PROP_FIRMWARE_REVISION => Ok(BacnetReadPropertyValue::CharacterString(
            device.firmware_revision.clone(),
        )),
        PROP_APPLICATION_SOFTWARE_VERSION => Ok(BacnetReadPropertyValue::CharacterString(
            device.application_software_version.clone(),
        )),
        PROP_PROTOCOL_REVISION => Ok(BacnetReadPropertyValue::Unsigned(u32::from(
            device.protocol_revision,
        ))),
        PROP_MAX_APDU_LENGTH_ACCEPTED => Ok(BacnetReadPropertyValue::Unsigned(u32::from(
            device.max_apdu_length_accepted,
        ))),
        PROP_SEGMENTATION_SUPPORTED => {
            let value = match device.segmentation_supported {
                crate::bacnet_server_contract::BacnetSegmentationSupport::Both => 0,
                crate::bacnet_server_contract::BacnetSegmentationSupport::Transmit => 1,
                crate::bacnet_server_contract::BacnetSegmentationSupport::Receive => 2,
                crate::bacnet_server_contract::BacnetSegmentationSupport::None => 3,
            };
            Ok(BacnetReadPropertyValue::Enumerated(value))
        }
        // Device Object identity, Object_List and protocol capability
        // fields are required properties, not optional Property_List entries.
        // This model currently exposes no additional optional Device fields.
        PROP_PROPERTY_LIST => array_element(Vec::new(), request.array_index),
        _ => Err(BacnetReadPropertyError::UnknownProperty),
    }
}

fn read_descriptor_identity(
    device: &BacnetServerDevice,
    request: BacnetReadPropertyRequest,
) -> Result<BacnetReadPropertyValue, BacnetReadPropertyError> {
    let id = request.object;
    let identity = device
        .auxiliary_objects
        .objects
        .values()
        .find(|object| object.id == id)
        .map(|object| (object.object_name.as_str(), object.description.as_str()))
        .or_else(|| {
            device
                .file_descriptors
                .objects
                .values()
                .find(|object| object.id == id)
                .map(|object| (object.object_name.as_str(), object.description.as_str()))
        })
        .or_else(|| {
            device
                .notification_classes
                .descriptors
                .values()
                .find(|object| object.id == id)
                .map(|object| (object.object_name.as_str(), object.description.as_str()))
        })
        .or_else(|| {
            device
                .event_enrollments
                .descriptors
                .values()
                .find(|object| object.id == id)
                .map(|object| (object.object_name.as_str(), object.description.as_str()))
        })
        .or_else(|| {
            device
                .calendars
                .descriptors
                .values()
                .find(|object| object.id == id)
                .map(|object| (object.object_name.as_str(), object.description.as_str()))
        })
        .or_else(|| {
            device
                .schedule_exports
                .descriptors
                .values()
                .find(|object| {
                    object.object_type_id() == id.object_type
                        && object.object_instance == id.instance
                })
                .map(|object| (object.object_name.as_str(), object.description.as_str()))
        })
        .or_else(|| {
            device
                .history_exports
                .descriptors
                .values()
                .find(|object| {
                    object.log_kind.object_type_id() == id.object_type
                        && object.object_instance == id.instance
                })
                .map(|object| (object.object_name.as_str(), object.description.as_str()))
        })
        .ok_or(BacnetReadPropertyError::UnknownObject)?;

    match request.property_id {
        PROP_OBJECT_IDENTIFIER => Ok(BacnetReadPropertyValue::ObjectIdentifier(id)),
        PROP_OBJECT_NAME => Ok(BacnetReadPropertyValue::CharacterString(
            identity.0.to_owned(),
        )),
        PROP_OBJECT_TYPE => Ok(BacnetReadPropertyValue::Enumerated(u32::from(
            id.object_type,
        ))),
        PROP_DESCRIPTION => Ok(BacnetReadPropertyValue::CharacterString(
            identity.1.to_owned(),
        )),
        // The three BACnet identity properties are mandatory and must not
        // be repeated in Property_List. Description is optional and is listed
        // only when the descriptor actually publishes it.
        PROP_PROPERTY_LIST => array_element(
            if identity.1.is_empty() {
                Vec::new()
            } else {
                vec![PROP_DESCRIPTION]
            }
            .into_iter()
            .map(BacnetReadPropertyValue::Unsigned)
            .collect(),
            request.array_index,
        ),
        _ => Err(BacnetReadPropertyError::UnknownProperty),
    }
}

fn read_export_property(
    object: &BacnetExportObject,
    request: BacnetReadPropertyRequest,
) -> Result<BacnetReadPropertyValue, BacnetReadPropertyError> {
    match request.property_id {
        PROP_OBJECT_IDENTIFIER => Ok(BacnetReadPropertyValue::ObjectIdentifier(object.id)),
        PROP_OBJECT_NAME => Ok(BacnetReadPropertyValue::CharacterString(
            object.object_name.clone(),
        )),
        PROP_OBJECT_TYPE => Ok(BacnetReadPropertyValue::Enumerated(u32::from(
            object.id.object_type,
        ))),
        PROP_DESCRIPTION => Ok(BacnetReadPropertyValue::CharacterString(
            object.description.clone(),
        )),
        PROP_PRESENT_VALUE => server_value(&object.present_value),
        PROP_OUT_OF_SERVICE => Ok(BacnetReadPropertyValue::Boolean(object.out_of_service)),
        PROP_STATUS_FLAGS => Ok(BacnetReadPropertyValue::BitString([
            false,
            false,
            false,
            object.out_of_service,
        ])),
        PROP_UNITS => object
            .units
            .map(|units| BacnetReadPropertyValue::Enumerated(u32::from(units)))
            .ok_or(BacnetReadPropertyError::UnknownProperty),
        PROP_PRIORITY_ARRAY if object.object_type.is_commandable() => array_element(
            object
                .priority_array
                .iter()
                .map(server_value)
                .collect::<Result<Vec<_>, _>>()?,
            request.array_index,
        ),
        PROP_RELINQUISH_DEFAULT if object.object_type.is_commandable() => {
            server_value(&object.relinquish_default)
        }
        PROP_PROPERTY_LIST => array_element(
            if object.description.is_empty() {
                Vec::new()
            } else {
                vec![PROP_DESCRIPTION]
            }
            .into_iter()
            .map(BacnetReadPropertyValue::Unsigned)
            .collect(),
            request.array_index,
        ),
        _ => Err(BacnetReadPropertyError::UnknownProperty),
    }
}

fn read_file_property(
    device: &BacnetServerDevice,
    request: BacnetReadPropertyRequest,
) -> Result<BacnetReadPropertyValue, BacnetReadPropertyError> {
    let file = device
        .file_descriptors
        .objects
        .values()
        .find(|file| file.id == request.object)
        .ok_or(BacnetReadPropertyError::UnknownObject)?;
    match request.property_id {
        PROP_OBJECT_IDENTIFIER => Ok(BacnetReadPropertyValue::ObjectIdentifier(file.id)),
        PROP_OBJECT_NAME => Ok(BacnetReadPropertyValue::CharacterString(
            file.object_name.clone(),
        )),
        PROP_OBJECT_TYPE => Ok(BacnetReadPropertyValue::Enumerated(u32::from(
            file.id.object_type,
        ))),
        PROP_DESCRIPTION => Ok(BacnetReadPropertyValue::CharacterString(
            file.description.clone(),
        )),
        PROP_ARCHIVE => Ok(BacnetReadPropertyValue::Boolean(file.archive)),
        PROP_FILE_TYPE => Ok(BacnetReadPropertyValue::CharacterString(
            file.file_type.clone(),
        )),
        PROP_MODIFICATION_DATE => Ok(BacnetReadPropertyValue::DateTime {
            date: file.modification_date,
            time: file.modification_time,
        }),
        PROP_FILE_ACCESS_METHOD => Ok(BacnetReadPropertyValue::Enumerated(
            match file.access_method {
                crate::bacnet_server_contract::BacnetServerFileAccessMethod::Stream => 0,
                crate::bacnet_server_contract::BacnetServerFileAccessMethod::Record => 1,
            },
        )),
        PROP_FILE_SIZE => Ok(BacnetReadPropertyValue::Unsigned(
            u32::try_from(file.file_size).map_err(|_| BacnetReadPropertyError::ValueOutOfRange)?,
        )),
        PROP_READ_ONLY => Ok(BacnetReadPropertyValue::Boolean(file.read_only)),
        // File_Type, File_Size, Modification_Date, Archive, Read_Only and
        // File_Access_Method are required File properties. Only Description
        // is optional in this descriptor contract.
        PROP_PROPERTY_LIST => array_element(
            if file.description.is_empty() {
                Vec::new()
            } else {
                vec![PROP_DESCRIPTION]
            }
            .into_iter()
            .map(BacnetReadPropertyValue::Unsigned)
            .collect(),
            request.array_index,
        ),
        _ => Err(BacnetReadPropertyError::UnknownProperty),
    }
}

fn read_schedule_property(
    device: &BacnetServerDevice,
    request: BacnetReadPropertyRequest,
) -> Result<BacnetReadPropertyValue, BacnetReadPropertyError> {
    let descriptor = device
        .schedule_exports
        .descriptors
        .values()
        .find(|schedule| {
            schedule.object_type_id() == request.object.object_type
                && schedule.object_instance == request.object.instance
        })
        .ok_or(BacnetReadPropertyError::UnknownObject)?;
    match request.property_id {
        PROP_OBJECT_IDENTIFIER => {
            return Ok(BacnetReadPropertyValue::ObjectIdentifier(request.object));
        }
        PROP_OBJECT_NAME => {
            return Ok(BacnetReadPropertyValue::CharacterString(
                descriptor.object_name.clone(),
            ));
        }
        PROP_OBJECT_TYPE => {
            return Ok(BacnetReadPropertyValue::Enumerated(u32::from(
                request.object.object_type,
            )));
        }
        PROP_DESCRIPTION => {
            return Ok(BacnetReadPropertyValue::CharacterString(
                descriptor.description.clone(),
            ));
        }
        PROP_PROPERTY_LIST => {
            let mut properties = Vec::new();
            if descriptor.program.is_some() || descriptor.wire_program.is_some() {
                // Exact Niagara BBacnetScheduleDescriptor OPTIONAL_PROPS:
                // Description, Weekly_Schedule and Exception_Schedule.
                properties.extend([
                    PROP_DESCRIPTION,
                    PROP_WEEKLY_SCHEDULE,
                    PROP_EXCEPTION_SCHEDULE,
                ]);
            }
            return array_element(
                properties
                    .into_iter()
                    .map(BacnetReadPropertyValue::Unsigned)
                    .collect(),
                request.array_index,
            );
        }
        _ => {}
    }
    if let Some(program) = descriptor.wire_program.as_ref() {
        return match request.property_id {
            PROP_PRESENT_VALUE => Ok(BacnetReadPropertyValue::ScheduleValue(
                program.present_value.clone(),
            )),
            PROP_STATUS_FLAGS => Ok(BacnetReadPropertyValue::BitString([
                false,
                false,
                false,
                program.out_of_service,
            ])),
            PROP_RELIABILITY => Ok(BacnetReadPropertyValue::Enumerated(0)),
            PROP_OUT_OF_SERVICE => Ok(BacnetReadPropertyValue::Boolean(program.out_of_service)),
            PROP_EFFECTIVE_PERIOD => Ok(BacnetReadPropertyValue::ScheduleDateRange(
                program.effective_period.clone(),
            )),
            PROP_WEEKLY_SCHEDULE => {
                let days: Vec<Vec<BacnetReadPropertyValue>> = program
                    .weekly_schedule
                    .days
                    .iter()
                    .map(|day| {
                        day.entries
                            .iter()
                            .cloned()
                            .map(BacnetReadPropertyValue::ScheduleWireTimeValue)
                            .collect()
                    })
                    .collect();
                match request.array_index {
                    None => Ok(BacnetReadPropertyValue::WeeklySchedule(days)),
                    Some(0) => Ok(BacnetReadPropertyValue::Unsigned(days.len() as u32)),
                    Some(index) => days
                        .get((index - 1) as usize)
                        .cloned()
                        .map(BacnetReadPropertyValue::Array)
                        .ok_or(BacnetReadPropertyError::InvalidArrayIndex),
                }
            }
            PROP_EXCEPTION_SCHEDULE => array_element(
                program
                    .exception_schedule
                    .iter()
                    .cloned()
                    .map(BacnetReadPropertyValue::ScheduleWireException)
                    .collect(),
                request.array_index,
            ),
            PROP_SCHEDULE_DEFAULT => Ok(BacnetReadPropertyValue::ScheduleValue(
                program.schedule_default.clone(),
            )),
            PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES => array_element(
                program
                    .list_of_object_property_references
                    .iter()
                    .copied()
                    .map(BacnetReadPropertyValue::ScheduleObjectPropertyReference)
                    .collect(),
                request.array_index,
            ),
            PROP_PRIORITY_FOR_WRITING => Ok(BacnetReadPropertyValue::Unsigned(u32::from(
                program.priority_for_writing,
            ))),
            _ => Err(BacnetReadPropertyError::UnknownProperty),
        };
    }
    let Some(program) = descriptor.program.as_ref() else {
        return Err(BacnetReadPropertyError::UnknownProperty);
    };
    match request.property_id {
        // Niagara resolves Present_Value from the live Schedule output. The
        // engineering descriptor has no Station clock/output snapshot, so do
        // not fabricate a value until the Station schedule executor is bound.
        PROP_PRESENT_VALUE => Err(BacnetReadPropertyError::PropertyNotSupported),
        PROP_STATUS_FLAGS => Ok(BacnetReadPropertyValue::BitString([false; 4])),
        PROP_RELIABILITY => Ok(BacnetReadPropertyValue::Enumerated(0)),
        PROP_OUT_OF_SERVICE => Ok(BacnetReadPropertyValue::Boolean(false)),
        PROP_EFFECTIVE_PERIOD => Ok(BacnetReadPropertyValue::ScheduleDateRange(
            program.effective_period.clone(),
        )),
        PROP_WEEKLY_SCHEDULE => {
            let days: Vec<Vec<BacnetReadPropertyValue>> = program
                .weekly_schedule
                .iter()
                .map(|day| {
                    day.entries
                        .iter()
                        .cloned()
                        .map(BacnetReadPropertyValue::ScheduleTimeValue)
                        .collect()
                })
                .collect();
            match request.array_index {
                None => Ok(BacnetReadPropertyValue::WeeklySchedule(days)),
                Some(0) => Ok(BacnetReadPropertyValue::Unsigned(days.len() as u32)),
                Some(index) => days
                    .get((index - 1) as usize)
                    .cloned()
                    .map(BacnetReadPropertyValue::Array)
                    .ok_or(BacnetReadPropertyError::InvalidArrayIndex),
            }
        }
        PROP_EXCEPTION_SCHEDULE => array_element(
            program
                .exception_schedule
                .iter()
                .cloned()
                .map(BacnetReadPropertyValue::ScheduleException)
                .collect(),
            request.array_index,
        ),
        PROP_SCHEDULE_DEFAULT => Ok(BacnetReadPropertyValue::ScheduleValue(
            program.schedule_default.clone(),
        )),
        PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES => array_element(
            program
                .list_of_object_property_references
                .iter()
                .copied()
                .map(BacnetReadPropertyValue::ScheduleObjectPropertyReference)
                .collect(),
            request.array_index,
        ),
        PROP_PRIORITY_FOR_WRITING => Ok(BacnetReadPropertyValue::Unsigned(u32::from(
            program.priority_for_writing,
        ))),
        _ => Err(BacnetReadPropertyError::UnknownProperty),
    }
}

fn read_calendar_property(
    device: &BacnetServerDevice,
    request: BacnetReadPropertyRequest,
) -> Result<BacnetReadPropertyValue, BacnetReadPropertyError> {
    let calendar = device
        .calendars
        .descriptors
        .values()
        .find(|calendar| calendar.id == request.object)
        .ok_or(BacnetReadPropertyError::UnknownObject)?;
    match request.property_id {
        PROP_OBJECT_IDENTIFIER => Ok(BacnetReadPropertyValue::ObjectIdentifier(calendar.id)),
        PROP_OBJECT_NAME => Ok(BacnetReadPropertyValue::CharacterString(
            calendar.object_name.clone(),
        )),

        PROP_OBJECT_TYPE => Ok(BacnetReadPropertyValue::Enumerated(u32::from(
            calendar.id.object_type,
        ))),
        PROP_DESCRIPTION => Ok(BacnetReadPropertyValue::CharacterString(
            calendar.description.clone(),
        )),
        PROP_PROPERTY_LIST => array_element(
            if calendar.description.is_empty() {
                Vec::new()
            } else {
                vec![PROP_DESCRIPTION]
            }
            .into_iter()
            .map(BacnetReadPropertyValue::Unsigned)
            .collect(),
            request.array_index,
        ),
        // Calendar Present_Value is the live calendar output and requires
        // the Station clock snapshot, not an inferred wall-clock read here.
        PROP_PRESENT_VALUE => Err(BacnetReadPropertyError::PropertyNotSupported),
        PROP_DATE_LIST => array_element(
            calendar
                .date_list
                .iter()
                .copied()
                .map(BacnetReadPropertyValue::CalendarEntry)
                .collect(),
            request.array_index,
        ),
        _ => Err(BacnetReadPropertyError::UnknownProperty),
    }
}

fn read_history_property(
    device: &BacnetServerDevice,
    request: BacnetReadPropertyRequest,
) -> Result<BacnetReadPropertyValue, BacnetReadPropertyError> {
    let descriptor = device
        .history_exports
        .descriptors
        .values()
        .find(|history| {
            history.log_kind.object_type_id() == request.object.object_type
                && history.object_instance == request.object.instance
        })
        .ok_or(BacnetReadPropertyError::UnknownObject)?;

    match request.property_id {
        PROP_OBJECT_IDENTIFIER => Ok(BacnetReadPropertyValue::ObjectIdentifier(request.object)),
        PROP_OBJECT_NAME => Ok(BacnetReadPropertyValue::CharacterString(
            descriptor.object_name.clone(),
        )),
        PROP_OBJECT_TYPE => Ok(BacnetReadPropertyValue::Enumerated(u32::from(
            request.object.object_type,
        ))),
        PROP_DESCRIPTION => Ok(BacnetReadPropertyValue::CharacterString(
            descriptor.description.clone(),
        )),
        // BBacnetNiagaraHistoryDescriptor includes Enable and Log_Buffer in
        // REQUIRED_PROPS but explicitly returns property-not-supported for RP.
        PROP_ENABLE | PROP_LOG_BUFFER => Err(BacnetReadPropertyError::PropertyNotSupported),
        PROP_STOP_WHEN_FULL => Ok(BacnetReadPropertyValue::Boolean(descriptor.stop_when_full)),
        PROP_BUFFER_SIZE => Ok(BacnetReadPropertyValue::Unsigned(descriptor.buffer_size)),
        // No alarm extension is configured on this export descriptor.
        PROP_EVENT_STATE => Ok(BacnetReadPropertyValue::Enumerated(0)),
        // Niagara returns zero for an irregular collection interval. The
        // AVIC export contract currently models irregular histories.
        PROP_LOG_INTERVAL => Ok(BacnetReadPropertyValue::Unsigned(0)),
        PROP_PROPERTY_LIST => array_element(
            [
                // Enable, Stop_When_Full, Buffer_Size, Log_Buffer, counters
                // and Event_State are required Trend Log properties. Only
                // optional fields actually modelled here are advertised.
                (!descriptor.description.is_empty()).then_some(PROP_DESCRIPTION),
                Some(PROP_LOG_INTERVAL),
            ]
            .into_iter()
            .flatten()
            .map(BacnetReadPropertyValue::Unsigned)
            .collect(),
            request.array_index,
        ),
        _ => Err(BacnetReadPropertyError::UnknownProperty),
    }
}

/// Resolve a confirmed ReadProperty request against the immutable Device
/// configuration snapshot. The APDU layer must map errors to BACnet Error
/// class/code and encode the returned value; it must not read Station state.
fn read_property_validated(
    device: &BacnetServerDevice,
    request: BacnetReadPropertyRequest,
) -> Result<BacnetReadPropertyAck, BacnetReadPropertyError> {
    let value =
        if request.object.object_type == 8 && request.object.instance == device.device_instance {
            if request.array_index.is_some()
                && !matches!(request.property_id, PROP_OBJECT_LIST | PROP_PROPERTY_LIST)
            {
                return Err(BacnetReadPropertyError::InvalidArrayIndex);
            }
            read_device_property(device, request)?
        } else if request.object.object_type
            == crate::bacnet_server_calendar::BACNET_CALENDAR_OBJECT_TYPE
        {
            if request.array_index.is_some()
                && !matches!(request.property_id, PROP_DATE_LIST | PROP_PROPERTY_LIST)
            {
                return Err(BacnetReadPropertyError::InvalidArrayIndex);
            }
            read_calendar_property(device, request)?
        } else if request.object.object_type == 10 {
            if request.array_index.is_some() && request.property_id != PROP_PROPERTY_LIST {
                return Err(BacnetReadPropertyError::InvalidArrayIndex);
            }
            read_file_property(device, request)?
        } else if request.object.object_type
            == crate::bacnet_server_schedule::BACNET_SCHEDULE_OBJECT_TYPE
        {
            if request.array_index.is_some()
                && !matches!(
                    request.property_id,
                    PROP_WEEKLY_SCHEDULE
                        | PROP_EXCEPTION_SCHEDULE
                        | PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES
                        | PROP_PROPERTY_LIST
                )
            {
                return Err(BacnetReadPropertyError::InvalidArrayIndex);
            }
            read_schedule_property(device, request)?
        } else if request.object.object_type == 20 {
            if request.array_index.is_some() && request.property_id != PROP_PROPERTY_LIST {
                return Err(BacnetReadPropertyError::InvalidArrayIndex);
            }
            read_history_property(device, request)?
        } else if let Ok(object) = device.export_table.get(request.object) {
            if request.array_index.is_some()
                && !matches!(
                    request.property_id,
                    PROP_PRIORITY_ARRAY | PROP_PROPERTY_LIST
                )
            {
                return Err(BacnetReadPropertyError::InvalidArrayIndex);
            }
            read_export_property(object, request)?
        } else {
            if request.array_index.is_some() && request.property_id != PROP_PROPERTY_LIST {
                return Err(BacnetReadPropertyError::InvalidArrayIndex);
            }
            read_descriptor_identity(device, request)?
        };
    Ok(BacnetReadPropertyAck {
        object: request.object,
        property_id: request.property_id,
        array_index: request.array_index,
        value,
    })
}

pub fn read_property(
    device: &BacnetServerDevice,
    request: BacnetReadPropertyRequest,
) -> Result<BacnetReadPropertyAck, BacnetReadPropertyError> {
    if device.validate().is_err() {
        return Err(BacnetReadPropertyError::InvalidDeviceObject);
    }
    read_property_validated(device, request)
}

/// BACnet ReadAccessSpecification: one object and its requested properties.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetReadAccessSpecification {
    pub object: BacnetObjectId,
    pub properties: Vec<BacnetPropertyReference>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPropertyReference {
    pub property_id: u32,
    pub array_index: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum BacnetReadPropertyResult {
    Value {
        ack: BacnetReadPropertyAck,
    },
    Error {
        object: BacnetObjectId,
        property_id: u32,
        array_index: Option<u32>,
        error: BacnetReadPropertyError,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetReadPropertyMultipleAck {
    pub results: Vec<BacnetReadPropertyResult>,
    pub property_result_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetReadPropertyMultipleError {
    InvalidDeviceObject,
    EmptySpecification,
    EmptyPropertyList,
    TooManyObjects,
    TooManyProperties,
}

pub const BACNET_RPM_MAX_OBJECTS: usize = 256;
pub const BACNET_RPM_MAX_PROPERTY_RESULTS: usize = 4096;

/// Resolve ReadPropertyMultiple without losing per-property BACnet errors.
/// A failed property does not discard successful siblings in the same ACK.
pub fn read_property_multiple(
    device: &BacnetServerDevice,
    specifications: &[BacnetReadAccessSpecification],
) -> Result<BacnetReadPropertyMultipleAck, BacnetReadPropertyMultipleError> {
    if device.validate().is_err() {
        return Err(BacnetReadPropertyMultipleError::InvalidDeviceObject);
    }
    if specifications.is_empty() {
        return Err(BacnetReadPropertyMultipleError::EmptySpecification);
    }
    if specifications.len() > BACNET_RPM_MAX_OBJECTS {
        return Err(BacnetReadPropertyMultipleError::TooManyObjects);
    }
    if specifications
        .iter()
        .any(|specification| specification.properties.is_empty())
    {
        return Err(BacnetReadPropertyMultipleError::EmptyPropertyList);
    }
    let count = specifications
        .iter()
        .try_fold(0usize, |total, specification| {
            total.checked_add(specification.properties.len())
        })
        .ok_or(BacnetReadPropertyMultipleError::TooManyProperties)?;
    if count > BACNET_RPM_MAX_PROPERTY_RESULTS {
        return Err(BacnetReadPropertyMultipleError::TooManyProperties);
    }

    let mut results = Vec::with_capacity(count);
    for specification in specifications {
        for property in &specification.properties {
            // BACnet's ALL/REQUIRED/OPTIONAL identifiers are RPM selectors,
            // not ordinary object properties. Resolve them from the object's
            // advertised Property_List and keep normal per-property errors.
            let selected: Vec<BacnetPropertyReference> = if matches!(
                property.property_id,
                PROP_ALL | PROP_REQUIRED | PROP_OPTIONAL
            ) {
                let property_list = read_property_validated(
                    device,
                    BacnetReadPropertyRequest {
                        object: specification.object,
                        property_id: PROP_PROPERTY_LIST,
                        array_index: None,
                    },
                );
                match property_list {
                    Ok(ack) => {
                        let BacnetReadPropertyValue::Array(values) = ack.value else {
                            return Err(BacnetReadPropertyMultipleError::InvalidDeviceObject);
                        };
                        let property_list: Vec<u32> = values
                            .into_iter()
                            .filter_map(|value| {
                                if let BacnetReadPropertyValue::Unsigned(id) = value {
                                    Some(id)
                                } else {
                                    None
                                }
                            })
                            .collect();
                        let mut required: Vec<u32> = match specification.object.object_type {
                            8 => vec![
                                PROP_OBJECT_IDENTIFIER,
                                PROP_OBJECT_NAME,
                                PROP_OBJECT_TYPE,
                                PROP_OBJECT_LIST,
                                PROP_VENDOR_IDENTIFIER,
                                PROP_VENDOR_NAME,
                                PROP_MODEL_NAME,
                                PROP_FIRMWARE_REVISION,
                                PROP_APPLICATION_SOFTWARE_VERSION,
                                PROP_PROTOCOL_REVISION,
                                PROP_MAX_APDU_LENGTH_ACCEPTED,
                                PROP_SEGMENTATION_SUPPORTED,
                            ],
                            10 => vec![
                                PROP_OBJECT_IDENTIFIER,
                                PROP_OBJECT_NAME,
                                PROP_OBJECT_TYPE,
                                PROP_FILE_TYPE,
                                PROP_FILE_SIZE,
                                PROP_MODIFICATION_DATE,
                                PROP_FILE_ACCESS_METHOD,
                            ],
                            17 => vec![
                                PROP_OBJECT_IDENTIFIER,
                                PROP_OBJECT_NAME,
                                PROP_OBJECT_TYPE,
                                PROP_PRESENT_VALUE,
                                PROP_EFFECTIVE_PERIOD,
                                PROP_SCHEDULE_DEFAULT,
                                PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES,
                                PROP_PRIORITY_FOR_WRITING,
                                PROP_STATUS_FLAGS,
                                PROP_RELIABILITY,
                                PROP_OUT_OF_SERVICE,
                            ],
                            6 => vec![
                                PROP_OBJECT_IDENTIFIER,
                                PROP_OBJECT_NAME,
                                PROP_OBJECT_TYPE,
                                PROP_PRESENT_VALUE,
                                PROP_DATE_LIST,
                            ],
                            20 => vec![
                                PROP_OBJECT_IDENTIFIER,
                                PROP_OBJECT_NAME,
                                PROP_OBJECT_TYPE,
                                PROP_ENABLE,
                                PROP_STOP_WHEN_FULL,
                                PROP_BUFFER_SIZE,
                                PROP_LOG_BUFFER,
                                PROP_RECORD_COUNT,
                                PROP_TOTAL_RECORD_COUNT,
                                PROP_EVENT_STATE,
                            ],
                            _ => vec![
                                PROP_OBJECT_IDENTIFIER,
                                PROP_OBJECT_NAME,
                                PROP_OBJECT_TYPE,
                                PROP_PRESENT_VALUE,
                                PROP_OUT_OF_SERVICE,
                                PROP_STATUS_FLAGS,
                            ],
                        };
                        // Commandable analog/binary/multistate/value objects
                        // require both arbitration properties in REQUIRED;
                        // they must not be advertised as optional Property_List.
                        if matches!(
                            specification.object.object_type,
                            1 | 2 | 4 | 5 | 14 | 19 | 40 | 45 | 48
                        ) {
                            required.extend([PROP_PRIORITY_ARRAY, PROP_RELINQUISH_DEFAULT]);
                        }
                        // Property_List omits BACnet's three mandatory
                        // properties. Build ALL from REQUIRED plus Property_List,
                        // preserving Niagara's required-first ordering.
                        let mut supported = required.to_vec();
                        for id in property_list {
                            if !supported.contains(&id) {
                                supported.push(id);
                            }
                        }
                        supported
                            .into_iter()
                            .filter(|id| match property.property_id {
                                PROP_ALL => true,
                                PROP_REQUIRED => required.contains(id),
                                PROP_OPTIONAL => !required.contains(id),
                                _ => false,
                            })
                            .map(|property_id| BacnetPropertyReference {
                                property_id,
                                array_index: None,
                            })
                            .collect()
                    }
                    Err(_) => vec![*property],
                }
            } else {
                vec![*property]
            };
            if results.len().saturating_add(selected.len()) > BACNET_RPM_MAX_PROPERTY_RESULTS {
                return Err(BacnetReadPropertyMultipleError::TooManyProperties);
            }
            for selected_property in &selected {
                let request = BacnetReadPropertyRequest {
                    object: specification.object,
                    property_id: selected_property.property_id,
                    array_index: selected_property.array_index,
                };
                results.push(match read_property_validated(device, request) {
                    Ok(ack) => BacnetReadPropertyResult::Value { ack },
                    Err(error) => BacnetReadPropertyResult::Error {
                        object: specification.object,
                        property_id: selected_property.property_id,
                        array_index: selected_property.array_index,
                        error,
                    },
                });
            }
        }
    }
    Ok(BacnetReadPropertyMultipleAck {
        property_result_count: results.len() as u32,
        results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_contract::{
        BacnetExportObject, BacnetExportObjectType, BacnetExportTable, BacnetPointBinding,
        BacnetSegmentationSupport, BacnetServerDevice, BacnetServerValue,
    };

    fn device() -> BacnetServerDevice {
        let mut exports = BacnetExportTable::default();
        let mut point = BacnetExportObject::new(
            BacnetObjectId {
                object_type: 1,
                instance: 7,
            },
            BacnetExportObjectType::AnalogOutput,
            "SupplyTemp".into(),
            BacnetPointBinding {
                station_id: "station-1".into(),
                point_id: "ahu.supply.temp".into(),
                generation: 1,
            },
            BacnetServerValue::Real(18.5),
        )
        .unwrap();
        point.description = "Supply air temperature setpoint".into();
        point.units = Some(62);
        point
            .write_present_value(
                BacnetServerValue::Real(21.0),
                crate::bacnet_server_contract::BacnetPriority(8),
            )
            .unwrap();
        exports.insert(point).unwrap();
        BacnetServerDevice {
            device_instance: 1234,
            object_name: "AVIC-Station".into(),
            vendor_identifier: 999,
            vendor_name: "AVIC".into(),
            model_name: "AVIC Core".into(),
            firmware_revision: "1.0".into(),
            application_software_version: "1.0".into(),
            protocol_revision: 24,
            max_apdu_length_accepted: 1476,
            segmentation_supported: BacnetSegmentationSupport::Both,
            export_table: exports,
            auxiliary_objects: Default::default(),
            export_folders: Default::default(),
            file_descriptors: Default::default(),
            notification_classes: Default::default(),
            event_enrollments: Default::default(),
            calendars: Default::default(),
            schedule_exports: Default::default(),
            history_exports: Default::default(),
        }
    }

    #[test]
    fn reads_device_object_identity_and_object_list_with_bacnet_array_semantics() {
        let device = device();
        let object_list = read_property(
            &device,
            BacnetReadPropertyRequest {
                object: BacnetObjectId {
                    object_type: 8,
                    instance: 1234,
                },
                property_id: PROP_OBJECT_LIST,
                array_index: None,
            },
        )
        .unwrap();
        assert_eq!(
            object_list.value,
            BacnetReadPropertyValue::Array(vec![
                BacnetReadPropertyValue::ObjectIdentifier(BacnetObjectId {
                    object_type: 8,
                    instance: 1234
                }),
                BacnetReadPropertyValue::ObjectIdentifier(BacnetObjectId {
                    object_type: 1,
                    instance: 7
                }),
            ])
        );
        let count = read_property(
            &device,
            BacnetReadPropertyRequest {
                object: BacnetObjectId {
                    object_type: 8,
                    instance: 1234,
                },
                property_id: PROP_OBJECT_LIST,
                array_index: Some(0),
            },
        )
        .unwrap();
        assert_eq!(count.value, BacnetReadPropertyValue::Unsigned(2));
        let first = read_property(
            &device,
            BacnetReadPropertyRequest {
                object: BacnetObjectId {
                    object_type: 8,
                    instance: 1234,
                },
                property_id: PROP_OBJECT_LIST,
                array_index: Some(1),
            },
        )
        .unwrap();
        assert_eq!(
            first.value,
            BacnetReadPropertyValue::ObjectIdentifier(BacnetObjectId {
                object_type: 8,
                instance: 1234
            })
        );
    }

    #[test]
    fn reads_point_properties_and_command_priority_array() {
        let device = device();
        let id = BacnetObjectId {
            object_type: 1,
            instance: 7,
        };
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_PRESENT_VALUE,
                    array_index: None,
                }
            )
            .unwrap()
            .value,
            BacnetReadPropertyValue::Real(21.0)
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_PRIORITY_ARRAY,
                    array_index: Some(8),
                }
            )
            .unwrap()
            .value,
            BacnetReadPropertyValue::Real(21.0)
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_PRIORITY_ARRAY,
                    array_index: Some(0),
                }
            )
            .unwrap()
            .value,
            BacnetReadPropertyValue::Unsigned(16)
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_STATUS_FLAGS,
                    array_index: None,
                }
            )
            .unwrap()
            .value,
            BacnetReadPropertyValue::BitString([false, false, false, false])
        );
    }

    #[test]
    fn reads_common_identity_properties_for_niagara_auxiliary_descriptors() {
        let mut device = device();
        device
            .calendars
            .insert(crate::bacnet_server_calendar::BacnetCalendarDescriptor {
                id: BacnetObjectId {
                    object_type: 6,
                    instance: 9,
                },
                object_name: "PublicHolidays".into(),
                description: "Public holiday dates".into(),
                component: crate::bacnet_server_contract::BacnetServerComponentBinding {
                    station_id: "station-1".into(),
                    component_id: "calendar.public".into(),
                    generation: 1,
                },
                date_list: vec![],
                folder_id: None,
                revision: 1,
            })
            .unwrap();
        device
            .schedule_exports
            .insert(
                crate::bacnet_server_resources::BacnetScheduleExportDescriptor {
                    object_instance: 11,
                    object_name: "AHU-Weekly".into(),
                    description: "AHU weekly schedule".into(),
                    source_mode:
                        crate::bacnet_server_resources::BacnetScheduleSourceMode::StationSchedule,
                    data_type: crate::bacnet_server_resources::BacnetScheduleDataType::Boolean,
                    binding: crate::bacnet_server_resources::BacnetScheduleBinding {
                        station_id: "station-1".into(),
                        schedule_id: "ahu.weekly".into(),
                        generation: 1,
                    },
                    folder_id: None,
                    property_revision: 1,
                    program: None,
            wire_program: None,
                },
            )
            .unwrap();
        device
            .history_exports
            .insert(
                crate::bacnet_server_resources::BacnetHistoryExportDescriptor {
                    object_instance: 12,
                    object_name: "AHU-Log".into(),
                    description: "AHU history log".into(),
                    log_kind: crate::bacnet_server_resources::BacnetTrendLogKind::TrendLog,
                    record_mode:
                        crate::bacnet_server_resources::BacnetHistoryRecordMode::TimestampedValue,
                    histories: vec![crate::bacnet_server_resources::BacnetHistoryBinding {
                        station_id: "station-1".into(),
                        history_id: "ahu.temp".into(),
                        generation: 1,
                    }],
                    buffer_size: 100,
                    stop_when_full: false,
                    enable: true,
                    folder_id: None,
                    property_revision: 1,
                },
            )
            .unwrap();

        for (id, name, description) in [
            (
                BacnetObjectId {
                    object_type: 6,
                    instance: 9,
                },
                "PublicHolidays",
                "Public holiday dates",
            ),
            (
                BacnetObjectId {
                    object_type: 17,
                    instance: 11,
                },
                "AHU-Weekly",
                "AHU weekly schedule",
            ),
            (
                BacnetObjectId {
                    object_type: 20,
                    instance: 12,
                },
                "AHU-Log",
                "AHU history log",
            ),
        ] {
            assert_eq!(
                read_property(
                    &device,
                    BacnetReadPropertyRequest {
                        object: id,
                        property_id: PROP_OBJECT_NAME,
                        array_index: None,
                    }
                )
                .unwrap()
                .value,
                BacnetReadPropertyValue::CharacterString(name.into())
            );
            assert_eq!(
                read_property(
                    &device,
                    BacnetReadPropertyRequest {
                        object: id,
                        property_id: PROP_DESCRIPTION,
                        array_index: None,
                    }
                )
                .unwrap()
                .value,
                BacnetReadPropertyValue::CharacterString(description.into())
            );
            assert_eq!(
                read_property(
                    &device,
                    BacnetReadPropertyRequest {
                        object: id,
                        property_id: PROP_OBJECT_IDENTIFIER,
                        array_index: None,
                    }
                )
                .unwrap()
                .value,
                BacnetReadPropertyValue::ObjectIdentifier(id)
            );
        }
    }

    #[test]
    fn property_list_contains_only_optional_properties_not_required_identity_fields() {
        let device = device();
        let device_id = BacnetObjectId {
            object_type: 8,
            instance: 1234,
        };
        let device_list = read_property(
            &device,
            BacnetReadPropertyRequest {
                object: device_id,
                property_id: PROP_PROPERTY_LIST,
                array_index: None,
            },
        )
        .unwrap();
        assert_eq!(
            device_list.value,
            BacnetReadPropertyValue::Array(Vec::new())
        );

        let point_id = BacnetObjectId {
            object_type: 1,
            instance: 7,
        };
        let point_list = read_property(
            &device,
            BacnetReadPropertyRequest {
                object: point_id,
                property_id: PROP_PROPERTY_LIST,
                array_index: None,
            },
        )
        .unwrap();
        assert_eq!(
            point_list.value,
            BacnetReadPropertyValue::Array(vec![BacnetReadPropertyValue::Unsigned(
                PROP_DESCRIPTION
            )])
        );

        for required in [
            PROP_OBJECT_IDENTIFIER,
            PROP_OBJECT_NAME,
            PROP_OBJECT_TYPE,
            PROP_PRESENT_VALUE,
            PROP_OUT_OF_SERVICE,
            PROP_STATUS_FLAGS,
            PROP_UNITS,
            PROP_PRIORITY_ARRAY,
            PROP_RELINQUISH_DEFAULT,
        ] {
            assert!(!matches!(
                &point_list.value,
                BacnetReadPropertyValue::Array(values)
                    if values.contains(&BacnetReadPropertyValue::Unsigned(required))
            ));
        }
    }

    #[test]
    fn read_property_multiple_preserves_successes_and_per_property_errors() {
        let device = device();
        let point = BacnetObjectId {
            object_type: 1,
            instance: 7,
        };
        let response = read_property_multiple(
            &device,
            &[
                BacnetReadAccessSpecification {
                    object: point,
                    properties: vec![
                        BacnetPropertyReference {
                            property_id: PROP_PRESENT_VALUE,
                            array_index: None,
                        },
                        BacnetPropertyReference {
                            property_id: 9999,
                            array_index: None,
                        },
                        BacnetPropertyReference {
                            property_id: PROP_PRIORITY_ARRAY,
                            array_index: Some(0),
                        },
                    ],
                },
                BacnetReadAccessSpecification {
                    object: BacnetObjectId {
                        object_type: 8,
                        instance: 1234,
                    },
                    properties: vec![BacnetPropertyReference {
                        property_id: PROP_OBJECT_NAME,
                        array_index: None,
                    }],
                },
            ],
        )
        .unwrap();
        assert_eq!(response.property_result_count, 4);
        assert!(matches!(
            response.results[0],
            BacnetReadPropertyResult::Value { .. }
        ));
        assert_eq!(
            response.results[1],
            BacnetReadPropertyResult::Error {
                object: point,
                property_id: 9999,
                array_index: None,
                error: BacnetReadPropertyError::UnknownProperty,
            }
        );
        assert!(matches!(
            response.results[2],
            BacnetReadPropertyResult::Value { .. }
        ));
        assert!(matches!(
            response.results[3],
            BacnetReadPropertyResult::Value { .. }
        ));
    }

    #[test]
    fn read_property_multiple_rejects_empty_and_unbounded_requests() {
        let device = device();
        assert_eq!(
            read_property_multiple(&device, &[]),
            Err(BacnetReadPropertyMultipleError::EmptySpecification)
        );
        assert_eq!(
            read_property_multiple(
                &device,
                &[BacnetReadAccessSpecification {
                    object: BacnetObjectId {
                        object_type: 1,
                        instance: 7
                    },
                    properties: vec![],
                },]
            ),
            Err(BacnetReadPropertyMultipleError::EmptyPropertyList)
        );
        let oversized = BacnetReadAccessSpecification {
            object: BacnetObjectId {
                object_type: 1,
                instance: 7,
            },
            properties: vec![
                BacnetPropertyReference {
                    property_id: PROP_PRESENT_VALUE,
                    array_index: None,
                };
                BACNET_RPM_MAX_PROPERTY_RESULTS + 1
            ],
        };
        assert_eq!(
            read_property_multiple(&device, &[oversized]),
            Err(BacnetReadPropertyMultipleError::TooManyProperties)
        );
    }

    #[test]
    fn rejects_unknown_objects_properties_and_invalid_array_indices() {
        let device = device();
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: BacnetObjectId {
                        object_type: 2,
                        instance: 99
                    },
                    property_id: PROP_PRESENT_VALUE,
                    array_index: None,
                }
            ),
            Err(BacnetReadPropertyError::UnknownObject)
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: BacnetObjectId {
                        object_type: 1,
                        instance: 7
                    },
                    property_id: 9999,
                    array_index: None,
                }
            ),
            Err(BacnetReadPropertyError::UnknownProperty)
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: BacnetObjectId {
                        object_type: 1,
                        instance: 7
                    },
                    property_id: PROP_PRIORITY_ARRAY,
                    array_index: Some(17),
                }
            ),
            Err(BacnetReadPropertyError::InvalidArrayIndex)
        );
    }
    #[test]
    fn reads_file_export_identity_access_method_and_size() {
        let mut device = device();
        device
            .file_descriptors
            .insert(crate::bacnet_server_contract::BacnetServerFileDescriptor {
                id: BacnetObjectId {
                    object_type: 10,
                    instance: 5,
                },
                object_name: "StationBackup".into(),
                description: "Station backup archive".into(),
                file_type: "application/octet-stream".into(),
                archive: false,
                modification_date: crate::bacnet_server_calendar::BacnetCalendarDate {
                    year: 126,
                    month: 12,
                    day: 19,
                    weekday: 6,
                },
                modification_time: crate::bacnet_server_calendar::BacnetTime {
                    hour: 12,
                    minute: 0,
                    second: 0,
                    hundredths: 0,
                },
                file: crate::bacnet_server_contract::BacnetServerFileBinding {
                    station_id: "station-1".into(),
                    file_id: "backup.station".into(),
                    generation: 1,
                },
                access_method: crate::bacnet_server_contract::BacnetServerFileAccessMethod::Stream,
                read_only: true,
                file_size: 4096,
                content_revision: 3,
                folder_id: None,
            })
            .unwrap();
        let id = BacnetObjectId {
            object_type: 10,
            instance: 5,
        };
        for (property_id, expected) in [
            (PROP_ARCHIVE, BacnetReadPropertyValue::Boolean(false)),
            (
                PROP_FILE_TYPE,
                BacnetReadPropertyValue::CharacterString("application/octet-stream".into()),
            ),
        ] {
            assert_eq!(
                read_property(
                    &device,
                    BacnetReadPropertyRequest {
                        object: id,
                        property_id,
                        array_index: None,
                    }
                )
                .unwrap()
                .value,
                expected
            );
        }
        assert!(matches!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_MODIFICATION_DATE,
                    array_index: None,
                }
            )
            .unwrap()
            .value,
            BacnetReadPropertyValue::DateTime { .. }
        ));
        let read = |property_id| {
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id,
                    array_index: None,
                },
            )
            .unwrap()
            .value
        };
        assert_eq!(
            read(PROP_FILE_ACCESS_METHOD),
            BacnetReadPropertyValue::Enumerated(0)
        );
        assert_eq!(
            read(PROP_FILE_SIZE),
            BacnetReadPropertyValue::Unsigned(4096)
        );
        assert_eq!(read(PROP_READ_ONLY), BacnetReadPropertyValue::Boolean(true));
        assert_eq!(
            read(PROP_OBJECT_NAME),
            BacnetReadPropertyValue::CharacterString("StationBackup".into())
        );
        assert_eq!(
            read(PROP_PROPERTY_LIST),
            BacnetReadPropertyValue::Array(
                [PROP_DESCRIPTION]
                    .into_iter()
                    .map(BacnetReadPropertyValue::Unsigned)
                    .collect()
            )
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_PROPERTY_LIST,
                    array_index: Some(0),
                },
            )
            .unwrap()
            .value,
            BacnetReadPropertyValue::Unsigned(1)
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_PROPERTY_LIST,
                    array_index: Some(1),
                },
            )
            .unwrap()
            .value,
            BacnetReadPropertyValue::Unsigned(PROP_DESCRIPTION)
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_FILE_SIZE,
                    array_index: Some(0),
                },
            ),
            Err(BacnetReadPropertyError::InvalidArrayIndex)
        );
        device
            .file_descriptors
            .objects
            .get_mut("10:5")
            .unwrap()
            .file_size = u64::from(u32::MAX) + 1;
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_FILE_SIZE,
                    array_index: None,
                },
            ),
            Err(BacnetReadPropertyError::ValueOutOfRange)
        );
    }

    #[test]
    fn reads_schedule_program_properties_with_bacnet_array_semantics() {
        let mut device = device();
        let mut program = crate::bacnet_server_schedule::BacnetScheduleProgram {
            value_type: crate::bacnet_server_schedule::ScheduleValueType::Boolean,
            effective_period: crate::bacnet_server_schedule::ScheduleDateRange {
                start: crate::bacnet_server_schedule::ScheduleDate {
                    year: 2026,
                    month: 1,
                    day: 1,
                },
                end: crate::bacnet_server_schedule::ScheduleDate {
                    year: 2026,
                    month: 12,
                    day: 31,
                },
            },
            weekly_schedule: std::array::from_fn(|_| {
                crate::bacnet_server_schedule::ScheduleDailyProgram { entries: vec![] }
            }),
            exception_schedule: vec![],
            schedule_default: crate::bacnet_server_schedule::ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![
                crate::bacnet_server_schedule::ScheduleObjectPropertyReference {
                    object_type: 2,
                    object_instance: 10,
                    property_id: PROP_PRESENT_VALUE,
                    array_index: None,
                },
            ],
            priority_for_writing: 8,
            calendar_reference: None,
        };
        program.weekly_schedule[0]
            .entries
            .push(crate::bacnet_server_schedule::ScheduleTimeValue {
                minute_of_day: 360,
                value: crate::bacnet_server_schedule::ScheduleValue::Boolean(true),
            });
        let descriptor = crate::bacnet_server_resources::BacnetScheduleExportDescriptor {
            object_instance: 11,
            object_name: "AHU-Weekly".into(),
            description: "AHU weekly schedule".into(),
            source_mode: crate::bacnet_server_resources::BacnetScheduleSourceMode::StationSchedule,
            data_type: crate::bacnet_server_resources::BacnetScheduleDataType::Boolean,
            binding: crate::bacnet_server_resources::BacnetScheduleBinding {
                station_id: "station-1".into(),
                schedule_id: "ahu.weekly".into(),
                generation: 1,
            },
            folder_id: None,
            property_revision: 1,
            program: Some(program.clone()),
                    wire_program: None,
        };
        device.schedule_exports.insert(descriptor).unwrap();
        let id = BacnetObjectId {
            object_type: 17,
            instance: 11,
        };
        let read = |property_id, array_index| {
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id,
                    array_index,
                },
            )
            .unwrap()
            .value
        };
        assert_eq!(
            read(PROP_SCHEDULE_DEFAULT, None),
            BacnetReadPropertyValue::ScheduleValue(
                crate::bacnet_server_schedule::ScheduleValue::Boolean(false)
            )
        );
        assert_eq!(
            read(PROP_PRIORITY_FOR_WRITING, None),
            BacnetReadPropertyValue::Unsigned(8)
        );
        assert_eq!(
            read(PROP_EFFECTIVE_PERIOD, None),
            BacnetReadPropertyValue::ScheduleDateRange(program.effective_period.clone())
        );
        assert!(matches!(
            read(PROP_WEEKLY_SCHEDULE, None),
            BacnetReadPropertyValue::WeeklySchedule(days)
                if days.len() == 7
                    && days[0] == vec![BacnetReadPropertyValue::ScheduleTimeValue(
                        program.weekly_schedule[0].entries[0].clone()
                    )]
        ));
        assert_eq!(
            read(PROP_WEEKLY_SCHEDULE, Some(0)),
            BacnetReadPropertyValue::Unsigned(7)
        );
        assert_eq!(
            read(PROP_WEEKLY_SCHEDULE, Some(1)),
            BacnetReadPropertyValue::Array(vec![BacnetReadPropertyValue::ScheduleTimeValue(
                program.weekly_schedule[0].entries[0].clone()
            )])
        );
        assert_eq!(
            read(PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES, Some(0)),
            BacnetReadPropertyValue::Unsigned(1)
        );
        assert_eq!(
            read(PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES, Some(1)),
            BacnetReadPropertyValue::ScheduleObjectPropertyReference(
                program.list_of_object_property_references[0]
            )
        );
        assert_eq!(
            read(PROP_EXCEPTION_SCHEDULE, Some(0)),
            BacnetReadPropertyValue::Unsigned(0)
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id: PROP_SCHEDULE_DEFAULT,
                    array_index: Some(1),
                },
            ),
            Err(BacnetReadPropertyError::InvalidArrayIndex)
        );
        let property_list = read(PROP_PROPERTY_LIST, None);
        let BacnetReadPropertyValue::Array(property_ids) = property_list else {
            panic!("Schedule Property_List must be an array");
        };
        assert_eq!(
            property_ids,
            vec![
                BacnetReadPropertyValue::Unsigned(PROP_DESCRIPTION),
                BacnetReadPropertyValue::Unsigned(PROP_WEEKLY_SCHEDULE),
                BacnetReadPropertyValue::Unsigned(PROP_EXCEPTION_SCHEDULE),
            ]
        );
        assert_eq!(
            read(PROP_PROPERTY_LIST, Some(0)),
            BacnetReadPropertyValue::Unsigned(property_ids.len() as u32)
        );
        for selector in [PROP_ALL, PROP_REQUIRED, PROP_OPTIONAL] {
            let ack = read_property_multiple(
                &device,
                &[BacnetReadAccessSpecification {
                    object: id,
                    properties: vec![BacnetPropertyReference {
                        property_id: selector,
                        array_index: None,
                    }],
                }],
            )
            .unwrap();
            assert_eq!(
                ack.results.len(),
                match selector {
                    PROP_ALL => 14,
                    PROP_REQUIRED => 11,
                    PROP_OPTIONAL => 3,
                    _ => unreachable!(),
                }
            );
            if selector != PROP_OPTIONAL {
                assert!(ack.results.iter().any(|result| matches!(
                    result,
                    BacnetReadPropertyResult::Error {
                        property_id: PROP_PRESENT_VALUE,
                        error: BacnetReadPropertyError::PropertyNotSupported,
                        ..
                    }
                )));
            }
        }
        let required = read_property_multiple(
            &device,
            &[BacnetReadAccessSpecification {
                object: id,
                properties: vec![BacnetPropertyReference {
                    property_id: PROP_REQUIRED,
                    array_index: None,
                }],
            }],
        )
        .unwrap();
        assert!(required.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack }
                if ack.property_id == PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES
        )));
        assert!(required.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Error {
                property_id: PROP_PRESENT_VALUE,
                error: BacnetReadPropertyError::PropertyNotSupported,
                ..
            }
        )));
    }

    #[test]
    fn reads_lossless_wire_schedule_values_without_rounding_time_precision() {
        use crate::bacnet_server_schedule::{
            BacnetScheduleTime, BacnetScheduleWireDailyProgram, BacnetScheduleWireProgram,
            BacnetScheduleWireTimeValue, BacnetScheduleWireWeeklyProgram, ScheduleDate,
            ScheduleDateRange, ScheduleObjectPropertyReference, ScheduleValue,
            ScheduleValueType,
        };
        use crate::bacnet_server_resources::{
            BacnetScheduleBinding, BacnetScheduleDataType, BacnetScheduleExportDescriptor,
            BacnetScheduleSourceMode,
        };

        let mut device = device();
        let mut days =
            std::array::from_fn(|_| BacnetScheduleWireDailyProgram { entries: vec![] });
        let time_value = BacnetScheduleWireTimeValue {
            time: BacnetScheduleTime {
                hour: 6,
                minute: 0,
                second: 1,
                hundredths: 25,
                unspecified: false,
            },
            value: ScheduleValue::Boolean(true),
        };
        days[0].entries.push(time_value.clone());
        let wire_program = BacnetScheduleWireProgram {
            value_type: ScheduleValueType::Boolean,
            present_value: ScheduleValue::Boolean(true),
            out_of_service: true,
            effective_period: ScheduleDateRange {
                start: ScheduleDate {
                    year: 2026,
                    month: 1,
                    day: 1,
                },
                end: ScheduleDate {
                    year: 2026,
                    month: 12,
                    day: 31,
                },
            },
            weekly_schedule: BacnetScheduleWireWeeklyProgram { days },
            exception_schedule: vec![],
            schedule_default: ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![ScheduleObjectPropertyReference {
                object_type: 2,
                object_instance: 10,
                property_id: PROP_PRESENT_VALUE,
                array_index: None,
            }],
            priority_for_writing: 8,
            calendar_reference: None,
        };
        wire_program.validate().unwrap();
        device
            .schedule_exports
            .insert(BacnetScheduleExportDescriptor {
                object_instance: 12,
                object_name: "AHU-Wire-Schedule".into(),
                description: "Full precision schedule".into(),
                source_mode: BacnetScheduleSourceMode::StationSchedule,
                data_type: BacnetScheduleDataType::Boolean,
                binding: BacnetScheduleBinding {
                    station_id: "station-1".into(),
                    schedule_id: "ahu.wire".into(),
                    generation: 1,
                },
                folder_id: None,
                property_revision: 1,
                program: None,
                wire_program: Some(wire_program.clone()),
            })
            .unwrap();

        let id = BacnetObjectId {
            object_type: 17,
            instance: 12,
        };
        let read = |property_id, array_index| {
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: id,
                    property_id,
                    array_index,
                },
            )
            .unwrap()
            .value
        };
        assert_eq!(
            read(PROP_SCHEDULE_DEFAULT, None),
            BacnetReadPropertyValue::ScheduleValue(ScheduleValue::Boolean(false))
        );
        assert_eq!(
            read(PROP_PRESENT_VALUE, None),
            BacnetReadPropertyValue::ScheduleValue(ScheduleValue::Boolean(true))
        );
        assert_eq!(
            read(PROP_OUT_OF_SERVICE, None),
            BacnetReadPropertyValue::Boolean(true)
        );
        assert_eq!(
            read(PROP_STATUS_FLAGS, None),
            BacnetReadPropertyValue::BitString([false, false, false, true])
        );
        assert!(matches!(
            read(PROP_WEEKLY_SCHEDULE, None),
            BacnetReadPropertyValue::WeeklySchedule(days)
                if days.len() == 7
                    && days[0] == vec![
                        BacnetReadPropertyValue::ScheduleWireTimeValue(time_value.clone())
                    ]
        ));
        assert_eq!(
            read(PROP_WEEKLY_SCHEDULE, Some(1)),
            BacnetReadPropertyValue::Array(vec![
                BacnetReadPropertyValue::ScheduleWireTimeValue(time_value)
            ])
        );
    }

    #[test]
    fn reads_calendar_date_list_with_bacnet_array_semantics_and_choice_types() {
        let mut device = device();
        let date = crate::bacnet_server_calendar::BacnetCalendarEntry::Date {
            date: crate::bacnet_server_calendar::BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 25,
                weekday: crate::bacnet_server_calendar::BACNET_CALENDAR_WILDCARD,
            },
        };
        let range = crate::bacnet_server_calendar::BacnetCalendarEntry::DateRange {
            start: crate::bacnet_server_calendar::BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 24,
                weekday: crate::bacnet_server_calendar::BACNET_CALENDAR_WILDCARD,
            },
            end: crate::bacnet_server_calendar::BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 26,
                weekday: crate::bacnet_server_calendar::BACNET_CALENDAR_WILDCARD,
            },
        };
        device
            .calendars
            .insert(crate::bacnet_server_calendar::BacnetCalendarDescriptor {
                id: BacnetObjectId {
                    object_type: 6,
                    instance: 9,
                },
                object_name: "PublicHolidays".into(),
                description: "Public holiday dates".into(),
                component: crate::bacnet_server_contract::BacnetServerComponentBinding {
                    station_id: "station-1".into(),
                    component_id: "calendar.public".into(),
                    generation: 1,
                },
                date_list: vec![date, range],
                folder_id: None,
                revision: 1,
            })
            .unwrap();

        let read = |array_index| {
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: BacnetObjectId {
                        object_type: 6,
                        instance: 9,
                    },
                    property_id: PROP_DATE_LIST,
                    array_index,
                },
            )
            .unwrap()
            .value
        };

        assert_eq!(read(Some(0)), BacnetReadPropertyValue::Unsigned(2));
        assert_eq!(read(Some(1)), BacnetReadPropertyValue::CalendarEntry(date));
        assert_eq!(read(Some(2)), BacnetReadPropertyValue::CalendarEntry(range));
        assert_eq!(
            read(None),
            BacnetReadPropertyValue::Array(vec![
                BacnetReadPropertyValue::CalendarEntry(date),
                BacnetReadPropertyValue::CalendarEntry(range),
            ])
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: BacnetObjectId {
                        object_type: 6,
                        instance: 9
                    },
                    property_id: PROP_OBJECT_NAME,
                    array_index: Some(1),
                },
            ),
            Err(BacnetReadPropertyError::InvalidArrayIndex)
        );
        let calendar = BacnetObjectId {
            object_type: 6,
            instance: 9,
        };
        let property_list = read_property(
            &device,
            BacnetReadPropertyRequest {
                object: calendar,
                property_id: PROP_PROPERTY_LIST,
                array_index: None,
            },
        )
        .unwrap();
        let BacnetReadPropertyValue::Array(property_ids) = property_list.value else {
            panic!("Calendar Property_List must be an array");
        };
        assert_eq!(
            property_ids,
            vec![BacnetReadPropertyValue::Unsigned(PROP_DESCRIPTION)]
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object: calendar,
                    property_id: PROP_PROPERTY_LIST,
                    array_index: Some(0),
                },
            )
            .unwrap()
            .value,
            BacnetReadPropertyValue::Unsigned(property_ids.len() as u32)
        );
        for selector in [PROP_ALL, PROP_REQUIRED, PROP_OPTIONAL] {
            let ack = read_property_multiple(
                &device,
                &[BacnetReadAccessSpecification {
                    object: calendar,
                    properties: vec![BacnetPropertyReference {
                        property_id: selector,
                        array_index: None,
                    }],
                }],
            )
            .unwrap();
            assert_eq!(
                ack.results.len(),
                match selector {
                    PROP_ALL => 6,
                    PROP_REQUIRED => 5,
                    PROP_OPTIONAL => 1,
                    _ => unreachable!(),
                }
            );
            if selector != PROP_OPTIONAL {
                assert!(ack.results.iter().any(|result| matches!(
                    result,
                    BacnetReadPropertyResult::Error {
                        property_id: PROP_PRESENT_VALUE,
                        error: BacnetReadPropertyError::PropertyNotSupported,
                        ..
                    }
                )));
            }
        }
        let required = read_property_multiple(
            &device,
            &[BacnetReadAccessSpecification {
                object: calendar,
                properties: vec![BacnetPropertyReference {
                    property_id: PROP_REQUIRED,
                    array_index: None,
                }],
            }],
        )
        .unwrap();
        assert!(required.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_DATE_LIST
        )));
        let optional = read_property_multiple(
            &device,
            &[BacnetReadAccessSpecification {
                object: calendar,
                properties: vec![BacnetPropertyReference {
                    property_id: PROP_OPTIONAL,
                    array_index: None,
                }],
            }],
        )
        .unwrap();
        assert_eq!(optional.results.len(), 1);
        assert!(optional.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_DESCRIPTION
        )));
    }
    #[test]
    fn reads_niagara_history_export_properties_and_rpm_selectors() {
        let mut device = device();
        device
            .history_exports
            .insert(
                crate::bacnet_server_resources::BacnetHistoryExportDescriptor {
                    object_instance: 17,
                    object_name: "AHU-Supply-Temperature".into(),
                    description: "Supply air temperature history".into(),
                    log_kind: crate::bacnet_server_resources::BacnetTrendLogKind::TrendLog,
                    record_mode:
                        crate::bacnet_server_resources::BacnetHistoryRecordMode::TimestampedValue,
                    histories: vec![crate::bacnet_server_resources::BacnetHistoryBinding {
                        station_id: "station-1".into(),
                        history_id: "ahu.supply.temperature".into(),
                        generation: 1,
                    }],
                    buffer_size: 512,
                    stop_when_full: false,
                    enable: true,
                    folder_id: None,
                    property_revision: 1,
                },
            )
            .unwrap();

        let object = BacnetObjectId {
            object_type: 20,
            instance: 17,
        };
        let read = |property_id| {
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object,
                    property_id,
                    array_index: None,
                },
            )
            .unwrap()
            .value
        };
        assert_eq!(
            read(PROP_STOP_WHEN_FULL),
            BacnetReadPropertyValue::Boolean(false)
        );
        assert_eq!(
            read(PROP_BUFFER_SIZE),
            BacnetReadPropertyValue::Unsigned(512)
        );
        assert_eq!(
            read(PROP_EVENT_STATE),
            BacnetReadPropertyValue::Enumerated(0)
        );
        assert_eq!(
            read(PROP_LOG_INTERVAL),
            BacnetReadPropertyValue::Unsigned(0)
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object,
                    property_id: PROP_ENABLE,
                    array_index: None
                },
            )
            .unwrap_err(),
            BacnetReadPropertyError::PropertyNotSupported,
        );
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object,
                    property_id: PROP_LOG_BUFFER,
                    array_index: None
                },
            )
            .unwrap_err(),
            BacnetReadPropertyError::PropertyNotSupported,
        );

        let BacnetReadPropertyValue::Array(property_ids) = read(PROP_PROPERTY_LIST) else {
            panic!("Niagara History Property_List must be an array");
        };
        assert_eq!(property_ids.len(), 2);
        assert!(!property_ids.contains(&BacnetReadPropertyValue::Unsigned(PROP_OBJECT_IDENTIFIER)));
        assert!(!property_ids.contains(&BacnetReadPropertyValue::Unsigned(PROP_OBJECT_NAME)));
        assert!(!property_ids.contains(&BacnetReadPropertyValue::Unsigned(PROP_OBJECT_TYPE)));
        for property in [PROP_DESCRIPTION, PROP_LOG_INTERVAL] {
            assert!(property_ids.contains(&BacnetReadPropertyValue::Unsigned(property)));
        }
        assert_eq!(PROP_BUFFER_SIZE, 126);
        assert_eq!(PROP_STOP_WHEN_FULL, 144);
        assert_eq!(PROP_LOG_BUFFER, 131);
        assert!(!property_ids.contains(&BacnetReadPropertyValue::Unsigned(PROP_PROPERTY_LIST)));
        assert_eq!(
            read_property(
                &device,
                BacnetReadPropertyRequest {
                    object,
                    property_id: PROP_PROPERTY_LIST,
                    array_index: Some(0),
                },
            )
            .unwrap()
            .value,
            BacnetReadPropertyValue::Unsigned(property_ids.len() as u32),
        );

        let required = read_property_multiple(
            &device,
            &[BacnetReadAccessSpecification {
                object,
                properties: vec![BacnetPropertyReference {
                    property_id: PROP_REQUIRED,
                    array_index: None,
                }],
            }],
        )
        .unwrap();
        assert_eq!(required.results.len(), 10);
        assert!(required.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Error {
                property_id: PROP_ENABLE,
                error: BacnetReadPropertyError::PropertyNotSupported,
                ..
            }
        )));
        assert!(required.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Error {
                property_id: PROP_LOG_BUFFER,
                error: BacnetReadPropertyError::PropertyNotSupported,
                ..
            }
        )));
        assert!(required.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_BUFFER_SIZE
        )));
        assert!(required.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_STOP_WHEN_FULL
        )));
        assert!(!required.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_DESCRIPTION
        )));

        let all = read_property_multiple(
            &device,
            &[BacnetReadAccessSpecification {
                object,
                properties: vec![BacnetPropertyReference {
                    property_id: PROP_ALL,
                    array_index: None,
                }],
            }],
        )
        .unwrap();
        assert_eq!(all.results.len(), 12);
        assert!(all.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_OBJECT_IDENTIFIER
        )));
        assert!(all.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_DESCRIPTION
        )));

        let optional = read_property_multiple(
            &device,
            &[BacnetReadAccessSpecification {
                object,
                properties: vec![BacnetPropertyReference {
                    property_id: PROP_OPTIONAL,
                    array_index: None,
                }],
            }],
        )
        .unwrap();
        assert_eq!(optional.results.len(), 2);
        assert!(optional.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_DESCRIPTION
        )));
        assert!(optional.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_LOG_INTERVAL
        )));
        assert!(!optional.results.iter().any(|result| matches!(
            result,
            BacnetReadPropertyResult::Value { ack } if ack.property_id == PROP_STOP_WHEN_FULL
        )));
    }

    #[test]
    fn rpm_all_required_optional_expand_from_export_property_list() {
        let device = device();
        let object = BacnetObjectId {
            object_type: 1,
            instance: 7,
        };
        let request = |property_id| BacnetReadAccessSpecification {
            object,
            properties: vec![BacnetPropertyReference {
                property_id,
                array_index: None,
            }],
        };
        let all = read_property_multiple(&device, &[request(PROP_ALL)]).unwrap();
        let required = read_property_multiple(&device, &[request(PROP_REQUIRED)]).unwrap();
        let optional = read_property_multiple(&device, &[request(PROP_OPTIONAL)]).unwrap();
        let ids = |ack: &BacnetReadPropertyMultipleAck| {
            ack.results
                .iter()
                .map(|result| match result {
                    BacnetReadPropertyResult::Value { ack } => ack.property_id,
                    BacnetReadPropertyResult::Error { property_id, .. } => *property_id,
                })
                .collect::<Vec<_>>()
        };
        let all_ids = ids(&all);
        let required_ids = ids(&required);
        let optional_ids = ids(&optional);
        assert!(all_ids.contains(&PROP_DESCRIPTION));
        assert!(all_ids.contains(&PROP_PRIORITY_ARRAY));
        assert!(required_ids.contains(&PROP_PRESENT_VALUE));
        assert!(required_ids.contains(&PROP_PRIORITY_ARRAY));
        assert!(required_ids.contains(&PROP_RELINQUISH_DEFAULT));
        assert!(!required_ids.contains(&PROP_DESCRIPTION));
        assert!(optional_ids.contains(&PROP_DESCRIPTION));
        assert!(!optional_ids.contains(&PROP_PRIORITY_ARRAY));
        assert!(!optional_ids.contains(&PROP_RELINQUISH_DEFAULT));
        assert!(required_ids.iter().all(|id| !optional_ids.contains(id)));
        assert_eq!(all.property_result_count as usize, all_ids.len());
    }
}

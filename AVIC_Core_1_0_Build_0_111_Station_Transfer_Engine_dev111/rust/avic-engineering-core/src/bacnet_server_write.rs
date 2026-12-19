//! Rust-owned BACnet WriteProperty / WritePropertyMultiple transaction gate.
//!
//! Niagara ZIP inventory includes confirmed WriteProperty and
//! WritePropertyMultiple request/ACK families. This module implements their
//! engineering-side transaction semantics for exported commandable points.
//! The C Worker is not an authority: it may decode requests and encode the
//! resulting ACK/Error only after Rust has authorized and committed them.

use crate::bacnet_server_calendar::{BacnetCalendarDate, BacnetTime};
use crate::bacnet_server_contract::{
    BacnetObjectId, BacnetPriority, BacnetServerDevice, BacnetServerError, BacnetServerValue,
    BacnetWriteOutcome,
};
use crate::bacnet_server_file::{
    validate_snapshot as validate_file_snapshot, BacnetFileContentSnapshot, BacnetFileTransferError,
};
use serde::{Deserialize, Serialize};

pub const BACNET_PROPERTY_PRESENT_VALUE: u32 = 85;
pub const BACNET_DEFAULT_WRITE_PRIORITY: u8 = 16;
pub const BACNET_MAX_WRITE_PROPERTY_MULTIPLE_ITEMS: usize = 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct BacnetWritePropertyRequest {
    pub object: BacnetObjectId,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub value: BacnetServerValue,
    /// BACnet omitted priority means priority 16 for commandable objects.
    pub priority: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetWritePrincipal {
    pub principal_id: String,
    pub station_id: String,
    pub expected_station_generation: u64,
    /// Current Rust Supervisor lease epoch; the authority callback must
    /// compare this against the live lease, not trust the caller's value.
    pub lease_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetWriteAuthorizationRequest {
    pub principal_id: String,
    pub station_id: String,
    pub station_generation: u64,
    pub lease_epoch: u64,
    pub object: BacnetObjectId,
    pub point_id: String,
    pub priority: BacnetPriority,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BacnetWriteAuditEvent {
    pub principal_id: String,
    pub station_id: String,
    pub station_generation: u64,
    pub lease_epoch: u64,
    pub object: BacnetObjectId,
    pub point_id: String,
    pub property_id: u32,
    pub priority: BacnetPriority,
    pub requested_value: BacnetServerValue,
    pub previous_value: BacnetServerValue,
    pub resulting_value: BacnetServerValue,
    pub resulting_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacnetWritePropertyAck {
    pub object: BacnetObjectId,
    pub property_id: u32,
    pub outcome: BacnetWriteOutcome,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BacnetWritePropertyMultipleAck {
    pub results: Vec<BacnetWritePropertyAck>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetServerWriteError {
    InvalidPrincipal,
    InvalidStationFence,
    TooManyProperties,
    UnsupportedProperty,
    ArrayIndexNotSupported,
    AuthorizationDenied(String),
    AuditUnavailable(String),
    UnknownFileObject,
    InvalidFileValue,
    FileReadOnly,
    FilePropertyNotWritable,
    UnknownFileProperty,
    FileStoreIo,
    FileTransfer(BacnetFileTransferError),
    Server(BacnetServerError),
    WriteMultipleItemFailed {
        index: usize,
        object: BacnetObjectId,
        property_id: u32,
        array_index: Option<u32>,
        error: Box<BacnetServerWriteError>,
    },
}

impl From<BacnetServerError> for BacnetServerWriteError {
    fn from(value: BacnetServerError) -> Self {
        Self::Server(value)
    }
}

/// Single WriteProperty, committed only after the Rust authority and audit
/// services accept the operation. The closures are server-side services:
/// callers cannot replace authorization with a request-supplied boolean.
pub fn write_property<Authorize, Audit>(
    device: &mut BacnetServerDevice,
    principal: &BacnetWritePrincipal,
    request: BacnetWritePropertyRequest,
    mut authorize: Authorize,
    mut audit: Audit,
) -> Result<BacnetWritePropertyAck, BacnetServerWriteError>
where
    Authorize: FnMut(&BacnetWriteAuthorizationRequest) -> Result<(), String>,
    Audit: FnMut(&[BacnetWriteAuditEvent]) -> Result<(), String>,
{
    let ack = write_property_multiple(
        device,
        principal,
        std::slice::from_ref(&request),
        &mut authorize,
        &mut audit,
    )
    .map_err(|error| match error {
        BacnetServerWriteError::WriteMultipleItemFailed { error, .. } => *error,
        other => other,
    })?;
    ack.results
        .into_iter()
        .next()
        .ok_or(BacnetServerWriteError::TooManyProperties)
}

/// WritePropertyMultiple is applied as one AVIC command transaction: all
/// entries are validated and authorized against a cloned export table, all
/// audit records are accepted, and only then is the table swapped in.
/// This prevents a failed item from leaving a partially changed priority
/// array. Input order is preserved, including repeated writes to one slot.
pub fn write_property_multiple<Authorize, Audit>(
    device: &mut BacnetServerDevice,
    principal: &BacnetWritePrincipal,
    requests: &[BacnetWritePropertyRequest],
    mut authorize: Authorize,
    mut audit: Audit,
) -> Result<BacnetWritePropertyMultipleAck, BacnetServerWriteError>
where
    Authorize: FnMut(&BacnetWriteAuthorizationRequest) -> Result<(), String>,
    Audit: FnMut(&[BacnetWriteAuditEvent]) -> Result<(), String>,
{
    if principal.principal_id.trim().is_empty() || principal.station_id.trim().is_empty() {
        return Err(BacnetServerWriteError::InvalidPrincipal);
    }
    if principal.expected_station_generation == 0 || principal.lease_epoch == 0 {
        return Err(BacnetServerWriteError::InvalidStationFence);
    }
    if requests.is_empty() || requests.len() > BACNET_MAX_WRITE_PROPERTY_MULTIPLE_ITEMS {
        return Err(BacnetServerWriteError::TooManyProperties);
    }

    let mut next_table = device.export_table.clone();
    let mut acks = Vec::with_capacity(requests.len());
    let mut audit_events = Vec::with_capacity(requests.len());

    for (index, request) in requests.iter().enumerate() {
        let item_error =
            |error: BacnetServerWriteError| BacnetServerWriteError::WriteMultipleItemFailed {
                index,
                object: request.object,
                property_id: request.property_id,
                array_index: request.array_index,
                error: Box::new(error),
            };
        if request.property_id != BACNET_PROPERTY_PRESENT_VALUE {
            return Err(item_error(BacnetServerWriteError::UnsupportedProperty));
        }
        if request.array_index.is_some() {
            return Err(item_error(BacnetServerWriteError::ArrayIndexNotSupported));
        }

        let priority = BacnetPriority(request.priority.unwrap_or(BACNET_DEFAULT_WRITE_PRIORITY));
        let current = next_table
            .get(request.object)
            .map_err(BacnetServerWriteError::from)
            .map_err(item_error)?;
        if current.point.station_id != principal.station_id
            || current.point.generation != principal.expected_station_generation
        {
            return Err(item_error(BacnetServerWriteError::InvalidStationFence));
        }

        let point_id = current.point.point_id.clone();
        let auth_request = BacnetWriteAuthorizationRequest {
            principal_id: principal.principal_id.clone(),
            station_id: principal.station_id.clone(),
            station_generation: current.point.generation,
            lease_epoch: principal.lease_epoch,
            object: request.object,
            point_id: current.point.point_id.clone(),
            priority,
        };
        authorize(&auth_request)
            .map_err(BacnetServerWriteError::AuthorizationDenied)
            .map_err(|error| item_error(error))?;

        let previous_value = current.present_value.clone();
        let outcome = next_table
            .get_mut(request.object)
            .map_err(BacnetServerWriteError::from)
            .map_err(item_error)?
            .write_present_value(request.value.clone(), priority)
            .map_err(BacnetServerWriteError::from)
            .map_err(item_error)?;
        audit_events.push(BacnetWriteAuditEvent {
            principal_id: principal.principal_id.clone(),
            station_id: principal.station_id.clone(),
            station_generation: principal.expected_station_generation,
            lease_epoch: principal.lease_epoch,
            object: request.object,
            point_id,
            property_id: request.property_id,
            priority,
            requested_value: request.value.clone(),
            previous_value,
            resulting_value: outcome.present_value.clone(),
            resulting_revision: outcome.value_revision,
        });
        acks.push(BacnetWritePropertyAck {
            object: request.object,
            property_id: request.property_id,
            outcome,
        });
    }

    // Finish every fallible model check before writing the durable audit.
    // After the audit service accepts the batch, the final table swap cannot fail.
    next_table.validate()?;
    audit(&audit_events).map_err(BacnetServerWriteError::AuditUnavailable)?;
    device.export_table = next_table;
    Ok(BacnetWritePropertyMultipleAck { results: acks })
}

/// Niagara BBacnetFileDescriptor WriteProperty authorization request.
/// The Station file binding, not a caller-provided path, identifies the target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetFileWriteAuthorizationRequest {
    pub principal_id: String,
    pub station_id: String,
    pub station_generation: u64,
    pub lease_epoch: u64,
    pub object: BacnetObjectId,
    pub file_id: String,
    pub property_id: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BacnetFileWriteAuditEvent {
    pub principal_id: String,
    pub station_id: String,
    pub station_generation: u64,
    pub lease_epoch: u64,
    pub object: BacnetObjectId,
    pub file_id: String,
    pub property_id: u32,
    pub previous_value: BacnetServerValue,
    pub requested_value: BacnetServerValue,
    pub resulting_content_revision: u64,
}

/// Only the Station store may persist this next descriptor/content pair.
/// The C Worker must not ACK WriteProperty until both are durably committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetFileDescriptorWriteCommit {
    pub descriptor: crate::bacnet_server_contract::BacnetServerFileDescriptor,
    pub snapshot: BacnetFileContentSnapshot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BacnetFileDescriptorWriteRequest {
    pub object: BacnetObjectId,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub value: BacnetServerValue,
}

/// Niagara BBacnetFileDescriptor's writable properties are deliberately
/// narrower than its readable Property_List: Description (28), Archive (13),
/// Object_Name (77), and File_Size (42) only when set to zero. File_Size=0
/// truncates the underlying file; all other File_Size values are rejected.
pub fn write_file_descriptor_property<Authorize, Audit>(
    device: &BacnetServerDevice,
    snapshot: &BacnetFileContentSnapshot,
    principal: &BacnetWritePrincipal,
    request: BacnetFileDescriptorWriteRequest,
    modification: (BacnetCalendarDate, BacnetTime),
    mut authorize: Authorize,
    mut audit: Audit,
) -> Result<BacnetFileDescriptorWriteCommit, BacnetServerWriteError>
where
    Authorize: FnMut(&BacnetFileWriteAuthorizationRequest) -> Result<(), String>,
    Audit: FnMut(&BacnetFileWriteAuditEvent) -> Result<(), String>,
{
    if principal.principal_id.trim().is_empty() || principal.station_id.trim().is_empty() {
        return Err(BacnetServerWriteError::InvalidPrincipal);
    }
    if principal.expected_station_generation == 0 || principal.lease_epoch == 0 {
        return Err(BacnetServerWriteError::InvalidStationFence);
    }
    let current = device
        .file_descriptors
        .objects
        .values()
        .find(|file| file.id == request.object)
        .ok_or(BacnetServerWriteError::UnknownFileObject)?;
    if request.array_index.is_some() && request.property_id != 371 {
        return Err(BacnetServerWriteError::ArrayIndexNotSupported);
    }
    current.validate().map_err(BacnetServerWriteError::Server)?;
    if current.file.station_id != principal.station_id
        || current.file.generation != principal.expected_station_generation
    {
        return Err(BacnetServerWriteError::InvalidStationFence);
    }
    validate_file_snapshot(current, snapshot).map_err(BacnetServerWriteError::FileTransfer)?;

    let (modification_date, modification_time) = modification;
    let (previous_value, requested_value, mut next_descriptor, next_snapshot) = match request
        .property_id
    {
        13 => {
            let BacnetServerValue::Boolean(value) = request.value.clone() else {
                return Err(BacnetServerWriteError::InvalidFileValue);
            };
            (
                BacnetServerValue::Boolean(current.archive),
                BacnetServerValue::Boolean(value),
                current.clone(),
                snapshot.clone(),
            )
        }
        28 => {
            let BacnetServerValue::Text(value) = request.value.clone() else {
                return Err(BacnetServerWriteError::InvalidFileValue);
            };
            (
                BacnetServerValue::Text(current.description.clone()),
                BacnetServerValue::Text(value),
                current.clone(),
                snapshot.clone(),
            )
        }
        77 => {
            let BacnetServerValue::Text(value) = request.value.clone() else {
                return Err(BacnetServerWriteError::InvalidFileValue);
            };
            // Niagara BacUtil.setObjectName decodes a CharacterString and
            // rejects only null/empty values before calling BComponent.setString.
            // It does not impose a 255-byte cap or scan other exported objects
            // for duplicate Object_Name values.
            if value.is_empty() {
                return Err(BacnetServerWriteError::InvalidFileValue);
            }
            (
                BacnetServerValue::Text(current.object_name.clone()),
                BacnetServerValue::Text(value),
                current.clone(),
                snapshot.clone(),
            )
        }
        42 => {
            if current.read_only {
                return Err(BacnetServerWriteError::FileReadOnly);
            }
            if request.value != BacnetServerValue::Unsigned(0) {
                return Err(BacnetServerWriteError::InvalidFileValue);
            }
            modification_date
                .validate()
                .map_err(|_| BacnetServerWriteError::InvalidFileValue)?;
            modification_time
                .validate()
                .map_err(|_| BacnetServerWriteError::InvalidFileValue)?;
            let next_revision = current.content_revision.checked_add(1).ok_or(
                BacnetServerWriteError::FileTransfer(BacnetFileTransferError::RevisionExhausted),
            )?;
            let mut next = snapshot.clone();
            match current.access_method {
                crate::bacnet_server_contract::BacnetServerFileAccessMethod::Stream => {
                    next.stream_data = Some(Vec::new());
                    next.records = None;
                }
                crate::bacnet_server_contract::BacnetServerFileAccessMethod::Record => {
                    next.stream_data = None;
                    next.records = Some(Vec::new());
                }
            }
            next.content_revision = next_revision;
            let mut descriptor = current.clone();
            descriptor.file_size = 0;
            descriptor.content_revision = next_revision;
            descriptor.modification_date = modification_date;
            descriptor.modification_time = modification_time;
            (
                BacnetServerValue::Unsigned(
                    u32::try_from(current.file_size)
                        .map_err(|_| BacnetServerWriteError::InvalidFileValue)?,
                ),
                BacnetServerValue::Unsigned(0),
                descriptor,
                next,
            )
        }
        41 | 43 | 71 | 75 | 79 | 99 | 371 => {
            return Err(BacnetServerWriteError::FilePropertyNotWritable);
        }
        _ => return Err(BacnetServerWriteError::UnknownFileProperty),
    };

    match request.property_id {
        13 => {
            let BacnetServerValue::Boolean(value) = requested_value else {
                unreachable!()
            };
            next_descriptor.archive = value;
        }
        28 => {
            let BacnetServerValue::Text(value) = requested_value.clone() else {
                unreachable!()
            };
            next_descriptor.description = value;
        }
        77 => {
            let BacnetServerValue::Text(value) = requested_value.clone() else {
                unreachable!()
            };
            next_descriptor.object_name = value;
        }
        42 => {}
        _ => unreachable!(),
    }
    next_descriptor
        .validate()
        .map_err(BacnetServerWriteError::Server)?;

    let auth_request = BacnetFileWriteAuthorizationRequest {
        principal_id: principal.principal_id.clone(),
        station_id: principal.station_id.clone(),
        station_generation: principal.expected_station_generation,
        lease_epoch: principal.lease_epoch,
        object: request.object,
        file_id: current.file.file_id.clone(),
        property_id: request.property_id,
    };
    authorize(&auth_request).map_err(BacnetServerWriteError::AuthorizationDenied)?;
    let audit_event = BacnetFileWriteAuditEvent {
        principal_id: principal.principal_id.clone(),
        station_id: principal.station_id.clone(),
        station_generation: principal.expected_station_generation,
        lease_epoch: principal.lease_epoch,
        object: request.object,
        file_id: current.file.file_id.clone(),
        property_id: request.property_id,
        previous_value,
        requested_value,
        resulting_content_revision: next_descriptor.content_revision,
    };
    audit(&audit_event).map_err(BacnetServerWriteError::AuditUnavailable)?;
    Ok(BacnetFileDescriptorWriteCommit {
        descriptor: next_descriptor,
        snapshot: next_snapshot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_contract::{
        BacnetExportObject, BacnetExportObjectType, BacnetPointBinding,
    };

    fn device() -> BacnetServerDevice {
        let mut device = BacnetServerDevice {
            device_instance: 1,
            object_name: "AVIC".into(),
            vendor_identifier: 999,
            vendor_name: "AVIC".into(),
            model_name: "Station".into(),
            firmware_revision: "1".into(),
            application_software_version: "1".into(),
            protocol_revision: 24,
            max_apdu_length_accepted: 1476,
            segmentation_supported: crate::bacnet_server_contract::BacnetSegmentationSupport::None,
            export_table: Default::default(),
            auxiliary_objects: Default::default(),
            export_folders: Default::default(),
            file_descriptors: Default::default(),
            notification_classes: Default::default(),
            event_enrollments: Default::default(),
            calendars: Default::default(),
            schedule_exports: Default::default(),
            history_exports: Default::default(),
        };
        let object = BacnetExportObject::new(
            BacnetObjectId {
                object_type: 2,
                instance: 7,
            },
            BacnetExportObjectType::AnalogValue,
            "zone-temp".into(),
            BacnetPointBinding {
                station_id: "station-a".into(),
                point_id: "zone.temp".into(),
                generation: 4,
            },
            BacnetServerValue::Real(18.0),
        )
        .unwrap();
        device.export_table.insert(object).unwrap();
        device
    }

    fn principal() -> BacnetWritePrincipal {
        BacnetWritePrincipal {
            principal_id: "operator-1".into(),
            station_id: "station-a".into(),
            expected_station_generation: 4,
            lease_epoch: 12,
        }
    }

    fn request(value: BacnetServerValue, priority: Option<u8>) -> BacnetWritePropertyRequest {
        BacnetWritePropertyRequest {
            object: BacnetObjectId {
                object_type: 2,
                instance: 7,
            },
            property_id: BACNET_PROPERTY_PRESENT_VALUE,
            array_index: None,
            value,
            priority,
        }
    }

    fn file_fixture(
        read_only: bool,
    ) -> (
        BacnetServerDevice,
        BacnetFileContentSnapshot,
        BacnetObjectId,
    ) {
        let mut device = device();
        let id = BacnetObjectId {
            object_type: 10,
            instance: 12,
        };
        let binding = crate::bacnet_server_contract::BacnetServerFileBinding {
            station_id: "station-a".into(),
            file_id: "backup.station".into(),
            generation: 4,
        };
        device
            .file_descriptors
            .insert(crate::bacnet_server_contract::BacnetServerFileDescriptor {
                id,
                object_name: "StationBackup".into(),
                description: "Station backup".into(),
                file_type: "application/octet-stream".into(),
                archive: false,
                modification_date: BacnetCalendarDate {
                    year: 126,
                    month: 12,
                    day: 19,
                    weekday: 6,
                },
                modification_time: BacnetTime {
                    hour: 12,
                    minute: 0,
                    second: 0,
                    hundredths: 0,
                },
                file: binding.clone(),
                access_method: crate::bacnet_server_contract::BacnetServerFileAccessMethod::Stream,
                read_only,
                file_size: 3,
                content_revision: 3,
                folder_id: None,
            })
            .unwrap();
        (
            device,
            BacnetFileContentSnapshot {
                binding,
                content_revision: 3,
                stream_data: Some(vec![1, 2, 3]),
                records: None,
            },
            id,
        )
    }

    fn file_write_request(
        object: BacnetObjectId,
        property_id: u32,
        value: BacnetServerValue,
    ) -> BacnetFileDescriptorWriteRequest {
        BacnetFileDescriptorWriteRequest {
            object,
            property_id,
            array_index: None,
            value,
        }
    }

    fn file_write_time() -> (BacnetCalendarDate, BacnetTime) {
        (
            BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 19,
                weekday: 6,
            },
            BacnetTime {
                hour: 14,
                minute: 30,
                second: 0,
                hundredths: 0,
            },
        )
    }

    #[test]
    fn write_property_defaults_to_priority_sixteen_and_audits_before_commit() {
        let mut device = device();
        let mut audit_count = 0;
        let ack = write_property(
            &mut device,
            &principal(),
            request(BacnetServerValue::Real(22.0), None),
            |auth| {
                assert_eq!(auth.principal_id, "operator-1");
                assert_eq!(auth.lease_epoch, 12);
                Ok(())
            },
            |events| {
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].previous_value, BacnetServerValue::Real(18.0));
                assert_eq!(events[0].priority, BacnetPriority(16));
                audit_count += events.len();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(ack.outcome.present_value, BacnetServerValue::Real(22.0));
        assert_eq!(ack.outcome.active_priority, Some(BacnetPriority(16)));
        assert_eq!(audit_count, 1);
    }

    #[test]
    fn null_relinquishes_priority_and_reveals_next_command() {
        let mut device = device();
        write_property(
            &mut device,
            &principal(),
            request(BacnetServerValue::Real(22.0), Some(8)),
            |_| Ok(()),
            |_| Ok(()),
        )
        .unwrap();
        let ack = write_property(
            &mut device,
            &principal(),
            request(BacnetServerValue::Null, Some(8)),
            |_| Ok(()),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(ack.outcome.present_value, BacnetServerValue::Real(18.0));
        assert_eq!(ack.outcome.active_priority, None);
    }

    #[test]
    fn input_objects_and_wrong_values_are_rejected_without_mutation() {
        let mut device = device();
        let id = BacnetObjectId {
            object_type: 0,
            instance: 8,
        };
        device
            .export_table
            .insert(
                BacnetExportObject::new(
                    id,
                    BacnetExportObjectType::AnalogInput,
                    "outside-temp".into(),
                    BacnetPointBinding {
                        station_id: "station-a".into(),
                        point_id: "outside.temp".into(),
                        generation: 4,
                    },
                    BacnetServerValue::Real(10.0),
                )
                .unwrap(),
            )
            .unwrap();
        let before = device.export_table.clone();
        assert!(matches!(
            write_property(
                &mut device,
                &principal(),
                BacnetWritePropertyRequest {
                    object: id,
                    ..request(BacnetServerValue::Real(11.0), None)
                },
                |_| Ok(()),
                |_| Ok(())
            ),
            Err(BacnetServerWriteError::Server(
                BacnetServerError::PropertyNotWritable
            ))
        ));
        assert_eq!(device.export_table, before);
    }

    #[test]
    fn authorization_denial_and_stale_generation_fail_closed() {
        let mut device = device();
        let before = device.export_table.clone();
        assert!(matches!(
            write_property(
                &mut device,
                &principal(),
                request(BacnetServerValue::Real(23.0), None),
                |_| Err("denied".into()),
                |_| Ok(())
            ),
            Err(BacnetServerWriteError::AuthorizationDenied(_))
        ));
        let mut stale = principal();
        stale.expected_station_generation = 3;
        assert_eq!(
            write_property(
                &mut device,
                &stale,
                request(BacnetServerValue::Real(23.0), None),
                |_| Ok(()),
                |_| Ok(())
            ),
            Err(BacnetServerWriteError::InvalidStationFence)
        );
        assert_eq!(device.export_table, before);
    }

    #[test]
    fn audit_failure_leaves_export_table_unchanged() {
        let mut device = device();
        let before = device.export_table.clone();
        assert!(matches!(
            write_property(
                &mut device,
                &principal(),
                request(BacnetServerValue::Real(23.0), None),
                |_| Ok(()),
                |_| Err("disk unavailable".into())
            ),
            Err(BacnetServerWriteError::AuditUnavailable(_))
        ));
        assert_eq!(device.export_table, before);
    }

    #[test]
    fn write_property_multiple_is_atomic_and_preserves_input_order() {
        let mut device = device();
        let before = device.export_table.clone();
        let requests = [
            request(BacnetServerValue::Real(21.0), Some(8)),
            request(BacnetServerValue::Real(24.0), Some(4)),
        ];
        let ack =
            write_property_multiple(&mut device, &principal(), &requests, |_| Ok(()), |_| Ok(()))
                .unwrap();
        assert_eq!(ack.results.len(), 2);
        assert_eq!(
            ack.results[0].outcome.present_value,
            BacnetServerValue::Real(21.0)
        );
        assert_eq!(
            ack.results[1].outcome.present_value,
            BacnetServerValue::Real(24.0)
        );
        assert_eq!(
            device
                .export_table
                .get(requests[0].object)
                .unwrap()
                .present_value,
            BacnetServerValue::Real(24.0)
        );
        assert_ne!(device.export_table, before);
    }

    #[test]
    fn write_property_multiple_rolls_back_when_later_authorization_is_denied() {
        let mut device = device();
        let before = device.export_table.clone();
        let mut authorization_calls = 0;
        let mut audit_called = false;
        let result = write_property_multiple(
            &mut device,
            &principal(),
            &[
                request(BacnetServerValue::Real(21.0), Some(8)),
                request(BacnetServerValue::Real(24.0), Some(4)),
            ],
            |_| {
                authorization_calls += 1;
                if authorization_calls == 2 {
                    Err("second point denied".into())
                } else {
                    Ok(())
                }
            },
            |_| {
                audit_called = true;
                Ok(())
            },
        );
        assert!(matches!(
            result,
            Err(BacnetServerWriteError::WriteMultipleItemFailed { error, .. })
                if matches!(*error, BacnetServerWriteError::AuthorizationDenied(_))
        ));
        assert_eq!(authorization_calls, 2);
        assert!(!audit_called);
        assert_eq!(device.export_table, before);
    }

    #[test]
    fn write_property_multiple_rolls_back_when_any_audit_append_fails() {
        let mut device = device();
        let before = device.export_table.clone();
        let mut calls = 0;
        let result = write_property_multiple(
            &mut device,
            &principal(),
            &[
                request(BacnetServerValue::Real(21.0), Some(8)),
                request(BacnetServerValue::Real(24.0), Some(4)),
            ],
            |_| Ok(()),
            |events| {
                calls += events.len();
                if calls > 0 {
                    Err("audit unavailable".into())
                } else {
                    Ok(())
                }
            },
        );
        assert!(matches!(
            result,
            Err(BacnetServerWriteError::AuditUnavailable(_))
        ));
        assert_eq!(device.export_table, before);
    }

    #[test]
    fn niagara_file_size_zero_truncates_file_after_authorization_and_audit() {
        let (device, snapshot, id) = file_fixture(false);
        let (date, time) = file_write_time();
        let mut authorized = false;
        let mut audited = false;
        let commit = write_file_descriptor_property(
            &device,
            &snapshot,
            &principal(),
            file_write_request(id, 42, BacnetServerValue::Unsigned(0)),
            (date, time),
            |request| {
                authorized = true;
                assert_eq!(request.file_id, "backup.station");
                assert_eq!(request.property_id, 42);
                assert_eq!(request.lease_epoch, 12);
                Ok(())
            },
            |event| {
                audited = true;
                assert_eq!(event.previous_value, BacnetServerValue::Unsigned(3));
                assert_eq!(event.requested_value, BacnetServerValue::Unsigned(0));
                assert_eq!(event.resulting_content_revision, 4);
                Ok(())
            },
        )
        .unwrap();
        assert!(authorized && audited);
        assert_eq!(commit.descriptor.file_size, 0);
        assert_eq!(commit.descriptor.content_revision, 4);
        assert_eq!(commit.snapshot.stream_data, Some(Vec::new()));
        assert_eq!(commit.snapshot.content_revision, 4);
        assert_eq!(commit.descriptor.modification_time, time);
    }

    #[test]
    fn niagara_file_description_archive_and_object_name_are_writable_properties() {
        let (device, snapshot, id) = file_fixture(false);
        let (date, time) = file_write_time();
        let description = write_file_descriptor_property(
            &device,
            &snapshot,
            &principal(),
            file_write_request(id, 28, BacnetServerValue::Text("Nightly export".into())),
            (date, time),
            |_| Ok(()),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(description.descriptor.description, "Nightly export");
        assert_eq!(description.descriptor.content_revision, 3);

        let archive = write_file_descriptor_property(
            &device,
            &snapshot,
            &principal(),
            file_write_request(id, 13, BacnetServerValue::Boolean(true)),
            (date, time),
            |_| Ok(()),
            |_| Ok(()),
        )
        .unwrap();
        assert!(archive.descriptor.archive);
        assert_eq!(archive.descriptor.content_revision, 3);

        let renamed = write_file_descriptor_property(
            &device,
            &snapshot,
            &principal(),
            file_write_request(id, 77, BacnetServerValue::Text("BackupCurrent".into())),
            (date, time),
            |_| Ok(()),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(renamed.descriptor.object_name, "BackupCurrent");
    }

    #[test]
    fn niagara_file_size_write_rejects_nonzero_and_read_only_files() {
        let (device, snapshot, id) = file_fixture(false);
        let (date, time) = file_write_time();
        assert_eq!(
            write_file_descriptor_property(
                &device,
                &snapshot,
                &principal(),
                file_write_request(id, 42, BacnetServerValue::Unsigned(1)),
                (date, time),
                |_| Ok(()),
                |_| Ok(()),
            ),
            Err(BacnetServerWriteError::InvalidFileValue)
        );

        let (read_only_device, read_only_snapshot, read_only_id) = file_fixture(true);
        assert_eq!(
            write_file_descriptor_property(
                &read_only_device,
                &read_only_snapshot,
                &principal(),
                file_write_request(read_only_id, 42, BacnetServerValue::Unsigned(0)),
                (date, time),
                |_| Ok(()),
                |_| Ok(()),
            ),
            Err(BacnetServerWriteError::FileReadOnly)
        );
    }

    #[test]
    fn file_descriptor_write_fails_closed_when_authorization_or_audit_fails() {
        let (device, snapshot, id) = file_fixture(false);
        let (date, time) = file_write_time();
        assert!(matches!(
            write_file_descriptor_property(
                &device,
                &snapshot,
                &principal(),
                file_write_request(id, 13, BacnetServerValue::Boolean(true)),
                (date, time),
                |_| Err("denied".into()),
                |_| Ok(()),
            ),
            Err(BacnetServerWriteError::AuthorizationDenied(_))
        ));
        assert!(matches!(
            write_file_descriptor_property(
                &device,
                &snapshot,
                &principal(),
                file_write_request(id, 13, BacnetServerValue::Boolean(true)),
                (date, time),
                |_| Ok(()),
                |_| Err("audit unavailable".into()),
            ),
            Err(BacnetServerWriteError::AuditUnavailable(_))
        ));
        assert!(!device.file_descriptors.get(id).unwrap().archive);
        assert_eq!(snapshot.stream_data, Some(vec![1, 2, 3]));
    }

    #[test]
    fn invalid_property_and_array_index_are_rejected() {
        let mut device = device();
        let mut unsupported = request(BacnetServerValue::Real(20.0), None);
        unsupported.property_id = 77;
        assert_eq!(
            write_property(
                &mut device,
                &principal(),
                unsupported,
                |_| Ok(()),
                |_| Ok(())
            ),
            Err(BacnetServerWriteError::UnsupportedProperty)
        );
        let mut indexed = request(BacnetServerValue::Real(20.0), None);
        indexed.array_index = Some(1);
        assert_eq!(
            write_property(&mut device, &principal(), indexed, |_| Ok(()), |_| Ok(())),
            Err(BacnetServerWriteError::ArrayIndexNotSupported)
        );
    }
    #[test]
    fn write_property_multiple_preserves_first_failed_item_reference() {
        let mut device = device();
        let bad = BacnetWritePropertyRequest {
            property_id: 28,
            ..request(BacnetServerValue::Real(21.0), None)
        };
        let error = write_property_multiple(
            &mut device,
            &principal(),
            &[request(BacnetServerValue::Real(20.0), None), bad],
            |_| Ok(()),
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            BacnetServerWriteError::WriteMultipleItemFailed {
                index: 1,
                object: BacnetObjectId { object_type: 2, instance: 7 },
                property_id: 28,
                array_index: None,
                error,
            } if matches!(*error, BacnetServerWriteError::UnsupportedProperty)
        ));
        assert_eq!(
            device
                .export_table
                .get(BacnetObjectId {
                    object_type: 2,
                    instance: 7,
                })
                .unwrap()
                .present_value,
            BacnetServerValue::Real(18.0)
        );
    }
}

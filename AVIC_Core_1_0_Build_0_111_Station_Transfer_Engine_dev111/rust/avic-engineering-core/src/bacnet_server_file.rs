//! Rust-owned BACnet File ReadFile/WriteFile transfer contract.
//!
//! Niagara's BACnet runtime inventory includes ReadFileConfig and
//! WriteFileConfig. This module validates bounded transfers against an
//! immutable Station file snapshot. It never opens local paths or commits
//! file bytes; WriteFile returns a revision-fenced Station-store plan.

use crate::bacnet_server_contract::{
    BacnetObjectId, BacnetServerDevice, BacnetServerFileAccessMethod, BacnetServerFileBinding,
    BacnetServerFileDescriptor,
};
use serde::{Deserialize, Serialize};

/// Niagara FileHandler rejects stream counts above Java's signed int range.
pub const BACNET_FILE_MAX_TRANSFER_OCTETS: usize = i32::MAX as usize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetFileContentSnapshot {
    pub binding: BacnetServerFileBinding,
    pub content_revision: u64,
    pub stream_data: Option<Vec<u8>>,
    pub records: Option<Vec<Vec<u8>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case")]
pub enum BacnetFileReadRequest {
    Stream {
        object: BacnetObjectId,
        start_position: i32,
        requested_octet_count: u32,
    },
    Record {
        object: BacnetObjectId,
        start_record: i32,
        requested_record_count: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case")]
pub enum BacnetFileReadAck {
    Stream {
        object: BacnetObjectId,
        file_start_position: u32,
        file_data: Vec<u8>,
        end_of_file: bool,
        content_revision: u64,
    },
    Record {
        object: BacnetObjectId,
        file_start_record: u32,
        file_record_data: Vec<Vec<u8>>,
        end_of_file: bool,
        content_revision: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case")]
pub enum BacnetFileWriteRequest {
    Stream {
        object: BacnetObjectId,
        start_position: i32,
        file_data: Vec<u8>,
        expected_content_revision: u64,
    },
    Record {
        object: BacnetObjectId,
        start_record: i32,
        file_record_data: Vec<Vec<u8>>,
        expected_content_revision: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case")]
pub enum BacnetFileWritePlan {
    Stream {
        binding: BacnetServerFileBinding,
        start_position: u32,
        file_data: Vec<u8>,
        expected_content_revision: u64,
    },
    Record {
        binding: BacnetServerFileBinding,
        start_record: u32,
        file_record_data: Vec<Vec<u8>>,
        expected_content_revision: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetFileTransferError {
    UnknownFile,
    InvalidDescriptor,
    StaleBinding,
    StaleContentRevision,
    AccessMethodMismatch,
    ReadOnly,
    NegativeOffsetUnsupported,
    TransferTooLarge,
    InvalidRange,
    InvalidSnapshot,
}

fn file_descriptor(
    device: &BacnetServerDevice,
    object: BacnetObjectId,
) -> Result<&BacnetServerFileDescriptor, BacnetFileTransferError> {
    device
        .file_descriptors
        .objects
        .values()
        .find(|file| file.id == object)
        .ok_or(BacnetFileTransferError::UnknownFile)
}

fn validate_snapshot(
    file: &BacnetServerFileDescriptor,
    snapshot: &BacnetFileContentSnapshot,
) -> Result<(), BacnetFileTransferError> {
    file.validate()
        .map_err(|_| BacnetFileTransferError::InvalidDescriptor)?;
    if file.file != snapshot.binding {
        return Err(BacnetFileTransferError::StaleBinding);
    }
    if file.content_revision != snapshot.content_revision {
        return Err(BacnetFileTransferError::StaleContentRevision);
    }
    match file.access_method {
        BacnetServerFileAccessMethod::Stream => {
            if snapshot.stream_data.is_none() || snapshot.records.is_some() {
                return Err(BacnetFileTransferError::InvalidSnapshot);
            }
            if snapshot
                .stream_data
                .as_ref()
                .map(|bytes| bytes.len() as u64)
                != Some(file.file_size)
            {
                return Err(BacnetFileTransferError::InvalidSnapshot);
            }
        }
        BacnetServerFileAccessMethod::Record => {
            let Some(records) = snapshot.records.as_ref() else {
                return Err(BacnetFileTransferError::InvalidSnapshot);
            };
            if snapshot.stream_data.is_some() || records.iter().any(Vec::is_empty) {
                return Err(BacnetFileTransferError::InvalidSnapshot);
            }
            let byte_count = records
                .iter()
                .try_fold(0u64, |total, record| total.checked_add(record.len() as u64));
            if byte_count != Some(file.file_size) {
                return Err(BacnetFileTransferError::InvalidSnapshot);
            }
        }
    }
    Ok(())
}

fn checked_window(start: i32, count: u32) -> Result<(usize, usize), BacnetFileTransferError> {
    if start < 0 {
        return Err(BacnetFileTransferError::NegativeOffsetUnsupported);
    }
    let count = usize::try_from(count).map_err(|_| BacnetFileTransferError::TransferTooLarge)?;
    if count > BACNET_FILE_MAX_TRANSFER_OCTETS {
        return Err(BacnetFileTransferError::TransferTooLarge);
    }
    Ok((start as usize, count))
}

pub fn read_file(
    device: &BacnetServerDevice,
    snapshot: &BacnetFileContentSnapshot,
    request: BacnetFileReadRequest,
) -> Result<BacnetFileReadAck, BacnetFileTransferError> {
    let object = match request {
        BacnetFileReadRequest::Stream { object, .. }
        | BacnetFileReadRequest::Record { object, .. } => object,
    };
    let file = file_descriptor(device, object)?;
    if matches!(request, BacnetFileReadRequest::Record { .. }) {
        // Niagara FileHandler accepts Stream Access only for AtomicReadFile.
        return Err(BacnetFileTransferError::AccessMethodMismatch);
    }
    validate_snapshot(file, snapshot)?;
    match request {
        BacnetFileReadRequest::Stream {
            start_position,
            requested_octet_count,
            ..
        } => {
            if file.access_method != BacnetServerFileAccessMethod::Stream {
                return Err(BacnetFileTransferError::AccessMethodMismatch);
            }
            let (start, count) = checked_window(start_position, requested_octet_count)?;
            let bytes = snapshot
                .stream_data
                .as_ref()
                .ok_or(BacnetFileTransferError::InvalidSnapshot)?;
            if start > bytes.len() {
                return Err(BacnetFileTransferError::InvalidRange);
            }
            let end = start.saturating_add(count).min(bytes.len());
            Ok(BacnetFileReadAck::Stream {
                object,
                file_start_position: start as u32,
                file_data: bytes[start..end].to_vec(),
                end_of_file: end == bytes.len(),
                content_revision: snapshot.content_revision,
            })
        }
        BacnetFileReadRequest::Record { .. } => Err(BacnetFileTransferError::AccessMethodMismatch),
    }
}

/// Validate WriteFile and produce a Station-store plan. The caller must
/// authorize the principal and recheck binding generation/revision atomically.
pub fn prepare_write_file(
    device: &BacnetServerDevice,
    snapshot: &BacnetFileContentSnapshot,
    request: BacnetFileWriteRequest,
) -> Result<BacnetFileWritePlan, BacnetFileTransferError> {
    let object = match &request {
        BacnetFileWriteRequest::Stream { object, .. }
        | BacnetFileWriteRequest::Record { object, .. } => *object,
    };
    let file = file_descriptor(device, object)?;
    if matches!(&request, BacnetFileWriteRequest::Record { .. }) {
        // Niagara FileHandler rejects Record Access before invoking the file.
        return Err(BacnetFileTransferError::AccessMethodMismatch);
    }
    validate_snapshot(file, snapshot)?;
    match request {
        BacnetFileWriteRequest::Stream {
            start_position,
            file_data,
            expected_content_revision,
            ..
        } => {
            if file.access_method != BacnetServerFileAccessMethod::Stream {
                return Err(BacnetFileTransferError::AccessMethodMismatch);
            }
            if file_data.len() > BACNET_FILE_MAX_TRANSFER_OCTETS {
                return Err(BacnetFileTransferError::TransferTooLarge);
            }
            if start_position < 0 {
                return Err(BacnetFileTransferError::NegativeOffsetUnsupported);
            }
            let start = start_position as usize;
            let current = snapshot
                .stream_data
                .as_ref()
                .ok_or(BacnetFileTransferError::InvalidSnapshot)?;
            if start > current.len() {
                return Err(BacnetFileTransferError::InvalidRange);
            }
            if file.read_only {
                return Err(BacnetFileTransferError::ReadOnly);
            }
            if expected_content_revision != snapshot.content_revision {
                return Err(BacnetFileTransferError::StaleContentRevision);
            }
            Ok(BacnetFileWritePlan::Stream {
                binding: snapshot.binding.clone(),
                start_position: start as u32,
                file_data,
                expected_content_revision,
            })
        }
        BacnetFileWriteRequest::Record { .. } => Err(BacnetFileTransferError::AccessMethodMismatch),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_contract::{
        BacnetExportTable, BacnetSegmentationSupport, BacnetServerDevice,
        BacnetServerFileDescriptor,
    };

    fn fixture(
        access_method: BacnetServerFileAccessMethod,
        read_only: bool,
    ) -> (
        BacnetServerDevice,
        BacnetFileContentSnapshot,
        BacnetObjectId,
    ) {
        let binding = BacnetServerFileBinding {
            station_id: "station-1".into(),
            file_id: "backup.station".into(),
            generation: 7,
        };
        let stream_data =
            (access_method == BacnetServerFileAccessMethod::Stream).then(|| b"abcdefghij".to_vec());
        let records = (access_method == BacnetServerFileAccessMethod::Record)
            .then(|| vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()]);
        let file_size = stream_data
            .as_ref()
            .map(|bytes| bytes.len() as u64)
            .unwrap_or_else(|| {
                records
                    .as_ref()
                    .unwrap()
                    .iter()
                    .map(|record| record.len() as u64)
                    .sum()
            });
        let mut device = BacnetServerDevice {
            device_instance: 100,
            object_name: "AVIC-BACnet-Server".into(),
            vendor_identifier: 1,
            vendor_name: "AVIC".into(),
            model_name: "AVIC Station".into(),
            firmware_revision: "1.0".into(),
            application_software_version: "1.0".into(),
            protocol_revision: 14,
            max_apdu_length_accepted: 1476,
            segmentation_supported: BacnetSegmentationSupport::Both,
            export_table: BacnetExportTable::default(),
            auxiliary_objects: Default::default(),
            export_folders: Default::default(),
            file_descriptors: Default::default(),
            notification_classes: Default::default(),
            event_enrollments: Default::default(),
            calendars: Default::default(),
            schedule_exports: Default::default(),
            history_exports: Default::default(),
        };
        let object = BacnetObjectId {
            object_type: 10,
            instance: 5,
        };
        device
            .file_descriptors
            .insert(BacnetServerFileDescriptor {
                id: object,
                object_name: "StationBackup".into(),
                description: "Station backup".into(),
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
                file: binding.clone(),
                access_method,
                read_only,
                file_size,
                content_revision: 3,
                folder_id: None,
            })
            .unwrap();
        (
            device,
            BacnetFileContentSnapshot {
                binding,
                content_revision: 3,
                stream_data,
                records,
            },
            object,
        )
    }

    #[test]
    fn reads_stream_window_and_reports_eof() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, true);
        let ack = read_file(
            &device,
            &snapshot,
            BacnetFileReadRequest::Stream {
                object,
                start_position: 3,
                requested_octet_count: 4,
            },
        )
        .unwrap();
        assert_eq!(
            ack,
            BacnetFileReadAck::Stream {
                object,
                file_start_position: 3,
                file_data: b"defg".to_vec(),
                end_of_file: false,
                content_revision: 3,
            }
        );
        let eof = read_file(
            &device,
            &snapshot,
            BacnetFileReadRequest::Stream {
                object,
                start_position: 8,
                requested_octet_count: 8,
            },
        )
        .unwrap();
        assert!(
            matches!(eof, BacnetFileReadAck::Stream { file_data, end_of_file: true, .. } if file_data == b"ij")
        );
    }

    #[test]
    fn rejects_record_access_as_niagara_server_file_handler_does() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Record, true);
        assert_eq!(
            read_file(
                &device,
                &snapshot,
                BacnetFileReadRequest::Record {
                    object,
                    start_record: 1,
                    requested_record_count: 2,
                },
            ),
            Err(BacnetFileTransferError::AccessMethodMismatch)
        );
    }

    #[test]
    fn rejects_stale_binding_wrong_access_and_invalid_windows() {
        let (device, mut snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, true);
        snapshot.binding.generation = 6;
        assert_eq!(
            read_file(
                &device,
                &snapshot,
                BacnetFileReadRequest::Stream {
                    object,
                    start_position: 0,
                    requested_octet_count: 1,
                }
            ),
            Err(BacnetFileTransferError::StaleBinding)
        );
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, true);
        assert_eq!(
            read_file(
                &device,
                &snapshot,
                BacnetFileReadRequest::Record {
                    object,
                    start_record: 0,
                    requested_record_count: 1,
                }
            ),
            Err(BacnetFileTransferError::AccessMethodMismatch)
        );
        assert_eq!(
            read_file(
                &device,
                &snapshot,
                BacnetFileReadRequest::Stream {
                    object,
                    start_position: -1,
                    requested_octet_count: 1,
                }
            ),
            Err(BacnetFileTransferError::NegativeOffsetUnsupported)
        );
        let zero = read_file(
            &device,
            &snapshot,
            BacnetFileReadRequest::Stream {
                object,
                start_position: 0,
                requested_octet_count: 0,
            },
        )
        .unwrap();
        assert!(
            matches!(zero, BacnetFileReadAck::Stream { file_data, end_of_file: false, .. } if file_data.is_empty())
        );
    }

    #[test]
    fn write_file_returns_revision_fenced_station_plan() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, false);
        assert_eq!(
            prepare_write_file(
                &device,
                &snapshot,
                BacnetFileWriteRequest::Stream {
                    object,
                    start_position: 4,
                    file_data: b"XY".to_vec(),
                    expected_content_revision: 3,
                }
            ),
            Ok(BacnetFileWritePlan::Stream {
                binding: snapshot.binding.clone(),
                start_position: 4,
                file_data: b"XY".to_vec(),
                expected_content_revision: 3,
            })
        );
        assert_eq!(
            prepare_write_file(
                &device,
                &snapshot,
                BacnetFileWriteRequest::Stream {
                    object,
                    start_position: 4,
                    file_data: b"XY".to_vec(),
                    expected_content_revision: 2,
                }
            ),
            Err(BacnetFileTransferError::StaleContentRevision)
        );
    }

    #[test]
    fn rejects_write_start_past_eof_as_niagara_server_does() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, false);
        assert_eq!(
            prepare_write_file(
                &device,
                &snapshot,
                BacnetFileWriteRequest::Stream {
                    object,
                    start_position: 14,
                    file_data: b"Z".to_vec(),
                    expected_content_revision: 3,
                }
            ),
            Err(BacnetFileTransferError::InvalidRange)
        );
    }

    #[test]
    fn writing_at_eof_is_append_and_is_accepted() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, false);
        assert_eq!(
            prepare_write_file(
                &device,
                &snapshot,
                BacnetFileWriteRequest::Stream {
                    object,
                    start_position: 10,
                    file_data: b"Z".to_vec(),
                    expected_content_revision: 3,
                }
            ),
            Ok(BacnetFileWritePlan::Stream {
                binding: snapshot.binding.clone(),
                start_position: 10,
                file_data: b"Z".to_vec(),
                expected_content_revision: 3,
            })
        );
    }

    #[test]
    fn read_only_export_never_produces_write_plan() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, true);
        assert_eq!(
            prepare_write_file(
                &device,
                &snapshot,
                BacnetFileWriteRequest::Stream {
                    object,
                    start_position: 0,
                    file_data: b"x".to_vec(),
                    expected_content_revision: 3,
                }
            ),
            Err(BacnetFileTransferError::ReadOnly)
        );
    }
}

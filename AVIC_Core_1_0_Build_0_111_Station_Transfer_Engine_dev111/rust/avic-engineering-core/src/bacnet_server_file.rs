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

pub const BACNET_FILE_MAX_TRANSFER_OCTETS: usize = 4096;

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
    ZeroLengthTransfer,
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
            if snapshot.stream_data.as_ref().map(|bytes| bytes.len() as u64)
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
            let byte_count = records.iter().try_fold(0u64, |total, record| {
                total.checked_add(record.len() as u64)
            });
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
    if count == 0 {
        return Err(BacnetFileTransferError::ZeroLengthTransfer);
    }
    let count = usize::try_from(count).map_err(|_| BacnetFileTransferError::TransferTooLarge)?;
    if count > BACNET_FILE_MAX_TRANSFER_OCTETS {
        return Err(BacnetFileTransferError::TransferTooLarge);
    }
    Ok((start as usize, count))
}

fn validate_record_window(records: &[Vec<u8>]) -> Result<(), BacnetFileTransferError> {
    let total = records.iter().try_fold(0usize, |total, record| {
        total.checked_add(record.len())
    }).ok_or(BacnetFileTransferError::TransferTooLarge)?;
    if total > BACNET_FILE_MAX_TRANSFER_OCTETS {
        return Err(BacnetFileTransferError::TransferTooLarge);
    }
    Ok(())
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
        BacnetFileReadRequest::Record {
            start_record,
            requested_record_count,
            ..
        } => {
            if file.access_method != BacnetServerFileAccessMethod::Record {
                return Err(BacnetFileTransferError::AccessMethodMismatch);
            }
            let (start, count) = checked_window(start_record, requested_record_count)?;
            let records = snapshot
                .records
                .as_ref()
                .ok_or(BacnetFileTransferError::InvalidSnapshot)?;
            if start > records.len() {
                return Err(BacnetFileTransferError::InvalidRange);
            }
            let end = start.saturating_add(count).min(records.len());
            validate_record_window(&records[start..end])?;
            Ok(BacnetFileReadAck::Record {
                object,
                file_start_record: start as u32,
                file_record_data: records[start..end].to_vec(),
                end_of_file: end == records.len(),
                content_revision: snapshot.content_revision,
            })
        }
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
    validate_snapshot(file, snapshot)?;
    if file.read_only {
        return Err(BacnetFileTransferError::ReadOnly);
    }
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
            if file_data.is_empty() {
                return Err(BacnetFileTransferError::ZeroLengthTransfer);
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
        BacnetFileWriteRequest::Record {
            start_record,
            file_record_data,
            expected_content_revision,
            ..
        } => {
            if file.access_method != BacnetServerFileAccessMethod::Record {
                return Err(BacnetFileTransferError::AccessMethodMismatch);
            }
            if file_record_data.is_empty() {
                return Err(BacnetFileTransferError::ZeroLengthTransfer);
            }
            if file_record_data.iter().any(Vec::is_empty) {
                return Err(BacnetFileTransferError::InvalidSnapshot);
            }
            validate_record_window(&file_record_data)?;
            if start_record < 0 {
                return Err(BacnetFileTransferError::NegativeOffsetUnsupported);
            }
            let start = start_record as usize;
            let current = snapshot
                .records
                .as_ref()
                .ok_or(BacnetFileTransferError::InvalidSnapshot)?;
            if start > current.len() {
                return Err(BacnetFileTransferError::InvalidRange);
            }
            if expected_content_revision != snapshot.content_revision {
                return Err(BacnetFileTransferError::StaleContentRevision);
            }
            Ok(BacnetFileWritePlan::Record {
                binding: snapshot.binding.clone(),
                start_record: start as u32,
                file_record_data,
                expected_content_revision,
            })
        }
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
        let (device, snapshot, object) =
            fixture(BacnetServerFileAccessMethod::Stream, true);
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
    fn reads_records_without_flattening_record_boundaries() {
        let (device, snapshot, object) =
            fixture(BacnetServerFileAccessMethod::Record, true);
        let ack = read_file(
            &device,
            &snapshot,
            BacnetFileReadRequest::Record {
                object,
                start_record: 1,
                requested_record_count: 2,
            },
        )
        .unwrap();
        assert_eq!(
            ack,
            BacnetFileReadAck::Record {
                object,
                file_start_record: 1,
                file_record_data: vec![b"two".to_vec(), b"three".to_vec()],
                end_of_file: true,
                content_revision: 3,
            }
        );
    }

    #[test]
    fn rejects_stale_binding_wrong_access_and_invalid_windows() {
        let (device, mut snapshot, object) =
            fixture(BacnetServerFileAccessMethod::Stream, true);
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
        let (device, snapshot, object) =
            fixture(BacnetServerFileAccessMethod::Stream, true);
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
        assert_eq!(
            read_file(
                &device,
                &snapshot,
                BacnetFileReadRequest::Stream {
                    object,
                    start_position: 0,
                    requested_octet_count: 0,
                }
            ),
            Err(BacnetFileTransferError::ZeroLengthTransfer)
        );
    }

    #[test]
    fn write_file_returns_revision_fenced_station_plan() {
        let (device, snapshot, object) =
            fixture(BacnetServerFileAccessMethod::Stream, false);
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
    fn read_only_export_never_produces_write_plan() {
        let (device, snapshot, object) =
            fixture(BacnetServerFileAccessMethod::Stream, true);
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

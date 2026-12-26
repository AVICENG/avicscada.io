//! Rust-owned BACnet File ReadFile/WriteFile transfer contract.
//!
//! Niagara's BACnet runtime inventory includes ReadFileConfig and
//! WriteFileConfig. This module validates bounded transfers against an
//! immutable Station file snapshot. It never opens local paths or commits
//! file bytes; WriteFile returns a revision-fenced Station-store plan.

use crate::bacnet_server_calendar::{BacnetCalendarDate, BacnetTime};
use crate::bacnet_server_contract::{
    BacnetObjectId, BacnetServerDevice, BacnetServerFileAccessMethod, BacnetServerFileBinding,
    BacnetServerFileDescriptor,
};
use crate::station_file_resource::MAX_STATION_FILE_CONTENT_BYTES;
use serde::{Deserialize, Serialize};

/// A single BACnet stream transfer is bounded by both Niagara's signed-int
/// limit and the canonical Station FileStore resource limit. This keeps a
/// valid protocol request from producing a value the Station cannot commit.
pub const BACNET_FILE_MAX_TRANSFER_OCTETS: usize =
    if (i32::MAX as usize) < MAX_STATION_FILE_CONTENT_BYTES {
        i32::MAX as usize
    } else {
        MAX_STATION_FILE_CONTENT_BYTES
    };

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
    RevisionExhausted,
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

pub(crate) fn validate_snapshot(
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

/// Result of applying a validated stream write to an immutable Station snapshot.
/// The Station persistence layer must durably commit both values together before
/// the BACnet C Worker is allowed to send the AtomicWriteFile ACK.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetFileWriteCommit {
    pub descriptor: BacnetServerFileDescriptor,
    pub snapshot: BacnetFileContentSnapshot,
}

/// Apply a prepared stream write without touching disk. This is the pure
/// compare-and-swap step used inside the Station store's per-file transaction:
/// it rejects a stale generation/revision and returns the complete next state.
/// The caller must persist descriptor + bytes atomically before acknowledging.
pub fn commit_write_file(
    descriptor: &BacnetServerFileDescriptor,
    snapshot: &BacnetFileContentSnapshot,
    plan: BacnetFileWritePlan,
    modification_date: BacnetCalendarDate,
    modification_time: BacnetTime,
) -> Result<BacnetFileWriteCommit, BacnetFileTransferError> {
    descriptor
        .validate()
        .map_err(|_| BacnetFileTransferError::InvalidDescriptor)?;
    modification_date
        .validate()
        .map_err(|_| BacnetFileTransferError::InvalidDescriptor)?;
    modification_time
        .validate()
        .map_err(|_| BacnetFileTransferError::InvalidDescriptor)?;
    match plan {
        BacnetFileWritePlan::Stream {
            binding,
            start_position,
            file_data,
            expected_content_revision,
        } => {
            if descriptor.access_method != BacnetServerFileAccessMethod::Stream {
                return Err(BacnetFileTransferError::AccessMethodMismatch);
            }
            // Enforce Read_Only at the state-transition boundary;
            // callers constructing a plan directly cannot bypass preparation.
            if descriptor.read_only {
                return Err(BacnetFileTransferError::ReadOnly);
            }
            if descriptor.file != binding || snapshot.binding != binding {
                return Err(BacnetFileTransferError::StaleBinding);
            }
            if descriptor.content_revision != expected_content_revision
                || snapshot.content_revision != expected_content_revision
            {
                return Err(BacnetFileTransferError::StaleContentRevision);
            }
            validate_snapshot(descriptor, snapshot)?;
            if file_data.len() > BACNET_FILE_MAX_TRANSFER_OCTETS {
                return Err(BacnetFileTransferError::TransferTooLarge);
            }
            let start = usize::try_from(start_position)
                .map_err(|_| BacnetFileTransferError::InvalidRange)?;
            let current = snapshot
                .stream_data
                .as_ref()
                .ok_or(BacnetFileTransferError::InvalidSnapshot)?;
            if start > current.len() {
                return Err(BacnetFileTransferError::InvalidRange);
            }
            let end = start
                .checked_add(file_data.len())
                .ok_or(BacnetFileTransferError::TransferTooLarge)?;
            let next_len = current.len().max(end);
            if next_len > MAX_STATION_FILE_CONTENT_BYTES {
                return Err(BacnetFileTransferError::TransferTooLarge);
            }
            let mut next_bytes = current.clone();
            if end > next_bytes.len() {
                next_bytes.resize(end, 0);
            }
            next_bytes[start..end].copy_from_slice(&file_data);
            let next_revision = expected_content_revision
                .checked_add(1)
                .ok_or(BacnetFileTransferError::RevisionExhausted)?;
            let mut next_descriptor = descriptor.clone();
            next_descriptor.file_size =
                u64::try_from(next_len).map_err(|_| BacnetFileTransferError::TransferTooLarge)?;
            next_descriptor.content_revision = next_revision;
            next_descriptor.modification_date = modification_date;
            next_descriptor.modification_time = modification_time;
            let next_snapshot = BacnetFileContentSnapshot {
                binding,
                content_revision: next_revision,
                stream_data: Some(next_bytes),
                records: None,
            };
            next_descriptor
                .validate()
                .map_err(|_| BacnetFileTransferError::InvalidDescriptor)?;
            Ok(BacnetFileWriteCommit {
                descriptor: next_descriptor,
                snapshot: next_snapshot,
            })
        }
        BacnetFileWritePlan::Record { .. } => Err(BacnetFileTransferError::AccessMethodMismatch),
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
            // The Niagara network FileHandler rejects every negative
            // AtomicWriteFile start position before calling the descriptor.
            // BBacnetFileDescriptor.writeFile has an internal -1 append case,
            // but that sentinel is not accepted on the server APDU path.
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
            let end = start
                .checked_add(file_data.len())
                .ok_or(BacnetFileTransferError::TransferTooLarge)?;
            if end.max(current.len()) > MAX_STATION_FILE_CONTENT_BYTES {
                return Err(BacnetFileTransferError::TransferTooLarge);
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
    fn commit_write_overwrites_and_appends_with_one_revision_step() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, false);
        let descriptor = file_descriptor(&device, object).unwrap().clone();
        let plan = prepare_write_file(
            &device,
            &snapshot,
            BacnetFileWriteRequest::Stream {
                object,
                start_position: 3,
                file_data: b"XYZ123".to_vec(),
                expected_content_revision: 3,
            },
        )
        .unwrap();
        let committed = commit_write_file(
            &descriptor,
            &snapshot,
            plan,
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
        .unwrap();
        assert_eq!(
            committed.snapshot.stream_data.as_deref(),
            Some(&b"abcXYZ123j"[..])
        );
        assert_eq!(committed.descriptor.file_size, 10);
        assert_eq!(committed.descriptor.content_revision, 4);
        assert_eq!(committed.snapshot.content_revision, 4);
        assert_eq!(committed.descriptor.modification_time.minute, 30);

        let append = BacnetFileWritePlan::Stream {
            binding: committed.snapshot.binding.clone(),
            start_position: 10,
            file_data: b"END".to_vec(),
            expected_content_revision: 4,
        };
        let appended = commit_write_file(
            &committed.descriptor,
            &committed.snapshot,
            append,
            BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 19,
                weekday: 6,
            },
            BacnetTime {
                hour: 14,
                minute: 31,
                second: 0,
                hundredths: 0,
            },
        )
        .unwrap();
        assert_eq!(
            appended.snapshot.stream_data.as_deref(),
            Some(&b"abcXYZ123jEND"[..])
        );
        assert_eq!(appended.descriptor.file_size, 13);
        assert_eq!(appended.descriptor.content_revision, 5);
    }

    #[test]
    fn commit_write_enforces_read_only_for_directly_constructed_plan() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, true);
        let descriptor = file_descriptor(&device, object).unwrap().clone();
        let plan = BacnetFileWritePlan::Stream {
            binding: snapshot.binding.clone(),
            start_position: 0,
            file_data: b"overwrite".to_vec(),
            expected_content_revision: snapshot.content_revision,
        };
        assert_eq!(
            commit_write_file(
                &descriptor,
                &snapshot,
                plan,
                BacnetCalendarDate {
                    year: 126,
                    month: 12,
                    day: 19,
                    weekday: 6
                },
                BacnetTime {
                    hour: 14,
                    minute: 30,
                    second: 0,
                    hundredths: 0
                },
            ),
            Err(BacnetFileTransferError::ReadOnly)
        );
        assert_eq!(snapshot.stream_data.as_deref(), Some(&b"abcdefghij"[..]));
    }

    #[test]
    fn commit_write_rejects_stale_revision_and_binding_without_mutation() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, false);
        let descriptor = file_descriptor(&device, object).unwrap().clone();
        let plan = BacnetFileWritePlan::Stream {
            binding: snapshot.binding.clone(),
            start_position: 0,
            file_data: b"new".to_vec(),
            expected_content_revision: 2,
        };
        assert_eq!(
            commit_write_file(
                &descriptor,
                &snapshot,
                plan,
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
            ),
            Err(BacnetFileTransferError::StaleContentRevision)
        );
        let mut stale = snapshot.clone();
        stale.binding.generation += 1;
        let plan = BacnetFileWritePlan::Stream {
            binding: snapshot.binding.clone(),
            start_position: 0,
            file_data: b"new".to_vec(),
            expected_content_revision: 3,
        };
        assert_eq!(
            commit_write_file(
                &descriptor,
                &stale,
                plan,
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
            ),
            Err(BacnetFileTransferError::StaleBinding)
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
    fn atomic_write_rejects_minus_one_append_sentinel_on_niagara_server_path() {
        let (device, snapshot, object) = fixture(BacnetServerFileAccessMethod::Stream, false);
        assert_eq!(
            prepare_write_file(
                &device,
                &snapshot,
                BacnetFileWriteRequest::Stream {
                    object,
                    start_position: -1,
                    file_data: b"append".to_vec(),
                    expected_content_revision: 3,
                }
            ),
            Err(BacnetFileTransferError::NegativeOffsetUnsupported)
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
    fn stream_write_cannot_exceed_station_file_store_capacity() {
        let (mut device, mut snapshot, object) =
            fixture(BacnetServerFileAccessMethod::Stream, false);
        let full_content = vec![0; MAX_STATION_FILE_CONTENT_BYTES];
        snapshot.stream_data = Some(full_content);
        device
            .file_descriptors
            .objects
            .get_mut(&format!("{}:{}", object.object_type, object.instance))
            .unwrap()
            .file_size = MAX_STATION_FILE_CONTENT_BYTES as u64;
        let descriptor = file_descriptor(&device, object).unwrap().clone();

        assert_eq!(
            prepare_write_file(
                &device,
                &snapshot,
                BacnetFileWriteRequest::Stream {
                    object,
                    start_position: MAX_STATION_FILE_CONTENT_BYTES as i32,
                    file_data: vec![1],
                    expected_content_revision: 3,
                },
            ),
            Err(BacnetFileTransferError::TransferTooLarge)
        );

        let plan = BacnetFileWritePlan::Stream {
            binding: snapshot.binding.clone(),
            start_position: MAX_STATION_FILE_CONTENT_BYTES as u32,
            file_data: vec![1],
            expected_content_revision: 3,
        };
        assert_eq!(
            commit_write_file(
                &descriptor,
                &snapshot,
                plan,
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
            ),
            Err(BacnetFileTransferError::TransferTooLarge)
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

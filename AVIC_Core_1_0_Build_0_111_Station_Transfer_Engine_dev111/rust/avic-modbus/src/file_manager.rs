//! Niagara BModbusServerStringRecord / File Manager lifecycle.
//!
//! The manager operates on the Station-owned ServerDeviceMemory image. It
//! validates file-number/range ownership before publishing component changes,
//! returns write intents for the Station command-admission path, and only
//! marks an input write successful after the caller confirms the admitted
//! transport completion. It never owns a socket or bypasses FC21 admission.

use crate::server::{ServerDeviceMemory, ServerFileRecord, ServerMemoryError, ServerStringRecordState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileManagerError {
    DuplicateRecord { file_number: u16, start_record: u16 },
    OverlappingRecordRange { file_number: u16, start_record: u16, record_length: u16 },
    UnknownRecord { file_number: u16, start_record: u16 },
    StaleWriteIntent { expected_revision: u64, actual_revision: u64 },
    Memory(ServerMemoryError),
}

impl From<ServerMemoryError> for FileManagerError {
    fn from(value: ServerMemoryError) -> Self { Self::Memory(value) }
}

/// Immutable write request produced by a String Record input change.
/// The Station must pass this payload through normal command admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecordWriteIntent {
    pub file_number: u16,
    pub start_record: u16,
    pub expected_revision: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileRecordDescriptor {
    pub file_number: u16,
    pub start_record: u16,
    pub record_length: u16,
    pub revision: u64,
    pub write_on_input_change: bool,
    pub write_successful: bool,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct StationFileManager;

impl StationFileManager {
    pub fn list(memory: &ServerDeviceMemory) -> Vec<FileRecordDescriptor> {
        memory.string_records.iter().map(|record| FileRecordDescriptor {
            file_number: record.file_number,
            start_record: record.start_record,
            record_length: record.record_length,
            revision: record.revision,
            write_on_input_change: record.write_on_input_change,
            write_successful: record.write_successful,
        }).collect()
    }

    /// Resolve one String Record by its Niagara File Number and start record.
    pub fn get(
        memory: &ServerDeviceMemory,
        file_number: u16,
        start_record: u16,
    ) -> Result<FileRecordDescriptor, FileManagerError> {
        Self::list(memory).into_iter()
            .find(|record| record.file_number == file_number && record.start_record == start_record)
            .ok_or(FileManagerError::UnknownRecord { file_number, start_record })
    }

    /// Read a raw FC20 File Record range through the same Unit-ID-owned
    /// Station memory used by the Modbus server dispatcher.
    pub fn read(
        memory: &ServerDeviceMemory,
        file_number: u16,
        start_record: u16,
        record_count: u16,
    ) -> Result<Vec<u8>, FileManagerError> {
        Ok(memory.read_file_records(file_number, start_record, record_count)?)
    }

    /// Create a Niagara String Record and its FC20/FC21 backing image as one
    /// atomic Station model change. File-number ranges may not overlap.
    pub fn create_string_record(
        memory: &mut ServerDeviceMemory,
        file_number: u16,
        start_record: u16,
        record_length: u16,
        padding: Option<Vec<u8>>,
        write_on_input_change: bool,
    ) -> Result<FileRecordDescriptor, FileManagerError> {
        Self::validate_range(memory, file_number, start_record, record_length, None)?;
        let mut staged = memory.clone();
        let mut state = ServerStringRecordState::new(
            file_number, start_record, record_length, padding,
        )?;
        state.write_on_input_change = write_on_input_change;
        let image = state.file_record();
        staged.string_records.push(state);
        staged.file_records.push(image);
        let descriptor = Self::list(&staged).into_iter()
            .find(|item| item.file_number == file_number && item.start_record == start_record)
            .expect("newly inserted String Record is present");
        *memory = staged;
        Ok(descriptor)
    }

    /// Remove the component and its matching file image together.
    pub fn remove_string_record(
        memory: &mut ServerDeviceMemory,
        file_number: u16,
        start_record: u16,
    ) -> Result<(), FileManagerError> {
        let Some(index) = memory.string_records.iter().position(|record|
            record.file_number == file_number && record.start_record == start_record
        ) else {
            return Err(FileManagerError::UnknownRecord { file_number, start_record });
        };
        let mut staged = memory.clone();
        staged.string_records.remove(index);
        staged.file_records.retain(|record|
            !(record.file_number == file_number && record.start_record == start_record)
        );
        *memory = staged;
        Ok(())
    }

    /// Replace String Record properties as one Station transaction. Existing
    /// output bytes are preserved up to the new capacity; new tail bytes use
    /// the configured repeating padding pattern (or zero when absent).
    pub fn replace_string_record(
        memory: &mut ServerDeviceMemory,
        file_number: u16,
        old_start_record: u16,
        new_start_record: u16,
        new_record_length: u16,
        padding: Option<Vec<u8>>,
        write_on_input_change: bool,
    ) -> Result<FileRecordDescriptor, FileManagerError> {
        Self::validate_replacement(
            memory, file_number, old_start_record, new_start_record, new_record_length,
        )?;
        let old_index = memory.string_records.iter().position(|record|
            record.file_number == file_number && record.start_record == old_start_record
        ).ok_or(FileManagerError::UnknownRecord {
            file_number, start_record: old_start_record,
        })?;
        let old = &memory.string_records[old_index];
        let old_input = old.input.clone();
        let old_output = old.output_bytes().to_vec();
        let old_revision = old.revision;
        let next_revision = old_revision.checked_add(1).ok_or(ServerMemoryError::RevisionExhausted)?;
        let old_write_successful = old.write_successful;

        let mut staged = memory.clone();
        let mut replacement = ServerStringRecordState::new(
            file_number, new_start_record, new_record_length, padding.clone(),
        )?;
        replacement.input = old_input;
        replacement.write_on_input_change = write_on_input_change;
        let capacity = usize::from(new_record_length) * 2;
        let mut bytes = vec![0; capacity];
        let copied = old_output.len().min(capacity);
        bytes[..copied].copy_from_slice(&old_output[..copied]);
        if copied < capacity {
            if let Some(pattern) = padding.as_deref().filter(|pattern| !pattern.is_empty()) {
                for (index, slot) in bytes[copied..].iter_mut().enumerate() {
                    *slot = pattern[index % pattern.len()];
                }
            }
        }
        replacement.complete_write(&bytes)?;
        replacement.revision = next_revision;
        replacement.write_successful = old_write_successful;

        staged.string_records[old_index] = replacement;
        staged.file_records.retain(|record|
            !(record.file_number == file_number && record.start_record == old_start_record)
        );
        staged.file_records.push(staged.string_records[old_index].file_record());
        let descriptor = Self::list(&staged).into_iter()
            .find(|item| item.file_number == file_number && item.start_record == new_start_record)
            .expect("replacement String Record is present");
        *memory = staged;
        Ok(descriptor)
    }

    /// Update the engineering input. When writeOnInputChange is enabled,
    /// return the exact fixed-size bytes to submit through Station admission.
    pub fn set_input(
        memory: &mut ServerDeviceMemory,
        file_number: u16,
        start_record: u16,
        value: impl Into<String>,
        encoded_input: &[u8],
    ) -> Result<Option<FileRecordWriteIntent>, FileManagerError> {
        let Some(index) = memory.string_records.iter().position(|record|
            record.file_number == file_number && record.start_record == start_record
        ) else {
            return Err(FileManagerError::UnknownRecord { file_number, start_record });
        };
        // Stage input and revision together. Exhaustion must not publish a
        // changed input with an unadvanceable fencing token.
        let mut staged = memory.clone();
        let record = &mut staged.string_records[index];
        let expected_revision = record.revision.checked_add(1)
            .ok_or(ServerMemoryError::RevisionExhausted)?;
        let bytes = record.set_input(value, encoded_input);
        record.revision = expected_revision;
        let intent = bytes.map(|bytes| FileRecordWriteIntent {
            file_number, start_record, expected_revision, bytes,
        });
        *memory = staged;
        Ok(intent)
    }

    /// Commit a completed input write only after Station admission/transport
    /// reports success. A stale ACK cannot overwrite a newer component value.
    pub fn complete_input_write(
        memory: &mut ServerDeviceMemory,
        intent: &FileRecordWriteIntent,
    ) -> Result<(), FileManagerError> {
        let Some(index) = memory.string_records.iter().position(|record|
            record.file_number == intent.file_number && record.start_record == intent.start_record
        ) else {
            return Err(FileManagerError::UnknownRecord {
                file_number: intent.file_number, start_record: intent.start_record,
            });
        };
        let actual_revision = memory.string_records[index].revision;
        if actual_revision != intent.expected_revision {
            return Err(FileManagerError::StaleWriteIntent {
                expected_revision: intent.expected_revision, actual_revision,
            });
        }
        let mut staged = memory.clone();
        staged.string_records[index].complete_write(&intent.bytes)?;
        let image = staged.string_records[index].file_record();
        let Some(image_index) = staged.file_records.iter().position(|record|
            record.file_number == intent.file_number && record.start_record == intent.start_record
        ) else {
            return Err(FileManagerError::UnknownRecord {
                file_number: intent.file_number, start_record: intent.start_record,
            });
        };
        staged.file_records[image_index] = image;
        *memory = staged;
        Ok(())
    }

    /// Apply a remotely admitted FC21 write to both the raw File Record image
    /// and the corresponding Niagara String Record component, atomically.
    pub fn apply_remote_write(
        memory: &mut ServerDeviceMemory,
        file_number: u16,
        start_record: u16,
        record_count: u16,
        bytes: &[u8],
    ) -> Result<Vec<u8>, FileManagerError> {
        let mut staged = memory.clone();
        let echoed = staged.write_file_records(file_number, start_record, record_count, bytes)?;
        *memory = staged;
        Ok(echoed)
    }

    fn validate_range(
        memory: &ServerDeviceMemory,
        file_number: u16,
        start_record: u16,
        record_length: u16,
        except: Option<(u16, u16)>,
    ) -> Result<(), FileManagerError> {
        if record_length == 0 {
            return Err(FileManagerError::Memory(ServerMemoryError::FileRecordUnavailable {
                file_number, start_record, record_count: record_length,
            }));
        }
        let start = u32::from(start_record);
        let end = start + u32::from(record_length);
        if end > u32::from(u16::MAX) + 1 {
            return Err(FileManagerError::Memory(ServerMemoryError::FileRecordUnavailable {
                file_number, start_record, record_count: record_length,
            }));
        }
        for record in &memory.file_records {
            if record.file_number != file_number
                || except == Some((record.file_number, record.start_record))
            {
                continue;
            }
            let other_start = u32::from(record.start_record);
            let other_end = other_start + record.record_count() as u32;
            if start < other_end && other_start < end {
                return Err(FileManagerError::OverlappingRecordRange {
                    file_number, start_record, record_length,
                });
            }
        }
        if memory.file_records.iter().any(|record|
            record.file_number == file_number && record.start_record == start_record
                && except != Some((record.file_number, record.start_record))
        ) {
            return Err(FileManagerError::DuplicateRecord { file_number, start_record });
        }
        Ok(())
    }

    /// Validate a replacement range before a property editor commits it.
    /// The caller can then remove/create within its Station transaction.
    pub fn validate_replacement(
        memory: &ServerDeviceMemory,
        file_number: u16,
        old_start_record: u16,
        new_start_record: u16,
        new_record_length: u16,
    ) -> Result<(), FileManagerError> {
        if !memory.string_records.iter().any(|record|
            record.file_number == file_number && record.start_record == old_start_record
        ) {
            return Err(FileManagerError::UnknownRecord { file_number, start_record: old_start_record });
        }
        Self::validate_range(
            memory, file_number, new_start_record, new_record_length,
            Some((file_number, old_start_record)),
        )
    }

    /// Construct a raw file record using Niagara's fixed 16-bit record length.
    pub fn raw_record(
        file_number: u16,
        start_record: u16,
        record_length: u16,
        source: &[u8],
    ) -> Result<ServerFileRecord, FileManagerError> {
        Ok(ServerFileRecord::from_string_record(
            file_number, start_record, record_length, source,
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_manager_get_and_read_resolve_the_same_station_owned_image() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(
            &mut memory, 17, 22, 2, Some(vec![0x5a]), false,
        ).unwrap();
        let descriptor = StationFileManager::get(&memory, 17, 22).unwrap();
        assert_eq!(descriptor.file_number, 17);
        assert_eq!(descriptor.record_length, 2);
        assert_eq!(StationFileManager::read(&memory, 17, 22, 2).unwrap(), [0x5a; 4]);
        assert!(matches!(
            StationFileManager::get(&memory, 17, 23),
            Err(FileManagerError::UnknownRecord { file_number: 17, start_record: 23 })
        ));
    }

    #[test]
    fn file_manager_read_rejects_ranges_outside_the_backing_file() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(
            &mut memory, 5, 10, 2, None, false,
        ).unwrap();
        assert!(matches!(
            StationFileManager::read(&memory, 5, 11, 2),
            Err(FileManagerError::Memory(ServerMemoryError::FileRecordUnavailable { .. }))
        ));
    }

    #[test]
    fn create_and_remove_string_record_updates_component_and_wire_image_atomically() {
        let mut memory = ServerDeviceMemory::default();
        let descriptor = StationFileManager::create_string_record(
            &mut memory, 7, 10, 4, Some(vec![0xee]), true,
        ).unwrap();
        assert_eq!(descriptor.record_length, 4);
        assert_eq!(memory.string_records.len(), 1);
        assert_eq!(memory.read_file_records(7, 10, 4).unwrap(), [0xee; 8]);
        StationFileManager::remove_string_record(&mut memory, 7, 10).unwrap();
        assert!(memory.string_records.is_empty());
        assert!(memory.file_records.is_empty());
    }

    #[test]
    fn overlapping_file_record_ranges_are_rejected_without_partial_insert() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(&mut memory, 2, 4, 4, None, false).unwrap();
        let before = memory.clone();
        let result = StationFileManager::create_string_record(
            &mut memory, 2, 7, 2, None, false,
        );
        assert!(matches!(result, Err(FileManagerError::OverlappingRecordRange { .. })));
        assert_eq!(memory, before);
    }

    #[test]
    fn replacing_string_record_properties_preserves_data_and_moves_file_image_atomically() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(&mut memory, 4, 1, 2, None, true).unwrap();
        StationFileManager::apply_remote_write(
            &mut memory, 4, 1, 2, &[0x41, 0x42, 0x43, 0x44],
        ).unwrap();
        let descriptor = StationFileManager::replace_string_record(
            &mut memory, 4, 1, 5, 3, Some(vec![0xee]), false,
        ).unwrap();
        assert_eq!(descriptor.start_record, 5);
        assert_eq!(descriptor.record_length, 3);
        assert_eq!(memory.read_file_records(4, 5, 3).unwrap(), [0x41, 0x42, 0x43, 0x44, 0xee, 0xee]);
        assert!(matches!(
            memory.read_file_records(4, 1, 1),
            Err(ServerMemoryError::FileRecordUnavailable { .. })
        ));
    }

    #[test]
    fn input_change_emits_admission_intent_and_ack_updates_output_image() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(&mut memory, 3, 0, 3, None, true).unwrap();
        let intent = StationFileManager::set_input(
            &mut memory, 3, 0, "ABC", b"ABC",
        ).unwrap().unwrap();
        assert_eq!(intent.bytes.len(), 6);
        assert!(!memory.string_records[0].write_successful);
        StationFileManager::complete_input_write(&mut memory, &intent).unwrap();
        assert!(memory.string_records[0].write_successful);
        assert_eq!(memory.read_file_records(3, 0, 3).unwrap(), b"ABC\0\0\0");
    }

    #[test]
    fn stale_input_write_ack_cannot_overwrite_a_newer_input_revision() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(&mut memory, 3, 0, 3, None, true).unwrap();
        let first = StationFileManager::set_input(&mut memory, 3, 0, "one", b"one").unwrap().unwrap();
        let second = StationFileManager::set_input(&mut memory, 3, 0, "two", b"two").unwrap().unwrap();
        assert_ne!(first.expected_revision, second.expected_revision);
        assert!(matches!(
            StationFileManager::complete_input_write(&mut memory, &first),
            Err(FileManagerError::StaleWriteIntent { .. })
        ));
        StationFileManager::complete_input_write(&mut memory, &second).unwrap();
        assert_eq!(memory.read_file_records(3, 0, 3).unwrap(), second.bytes);
    }

    #[test]
    fn remote_file_record_write_updates_string_component_and_revision() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(&mut memory, 9, 2, 2, None, false).unwrap();
        StationFileManager::apply_remote_write(
            &mut memory, 9, 2, 2, &[0x41, 0x42, 0x43, 0x44],
        ).unwrap();
        assert_eq!(memory.string_records[0].output, "ABCD");
        assert_eq!(memory.string_records[0].revision, 1);
    }
}


    #[test]
    fn input_revision_exhaustion_does_not_publish_a_new_input() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(&mut memory, 3, 0, 2, None, true).unwrap();
        memory.string_records[0].revision = u64::MAX;
        let before = memory.clone();
        let result = StationFileManager::set_input(&mut memory, 3, 0, "new", b"new");
        assert!(matches!(
            result,
            Err(FileManagerError::Memory(ServerMemoryError::RevisionExhausted))
        ));
        assert_eq!(memory, before);
    }

    #[test]
    fn remote_fc21_revision_exhaustion_preserves_both_component_and_file_image() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(&mut memory, 9, 2, 2, None, false).unwrap();
        memory.string_records[0].revision = u64::MAX;
        let before = memory.clone();
        let result = StationFileManager::apply_remote_write(
            &mut memory, 9, 2, 2, &[0x41, 0x42, 0x43, 0x44],
        );
        assert!(matches!(
            result,
            Err(FileManagerError::Memory(ServerMemoryError::RevisionExhausted))
        ));
        assert_eq!(memory, before);
    }

    #[test]
    fn replacing_string_record_rejects_revision_exhaustion_atomically() {
        let mut memory = ServerDeviceMemory::default();
        StationFileManager::create_string_record(&mut memory, 4, 1, 2, None, false).unwrap();
        memory.string_records[0].revision = u64::MAX;
        let before = memory.clone();
        let result = StationFileManager::replace_string_record(
            &mut memory, 4, 1, 5, 3, None, false,
        );
        assert!(matches!(
            result,
            Err(FileManagerError::Memory(ServerMemoryError::RevisionExhausted))
        ));
        assert_eq!(memory, before);
    }

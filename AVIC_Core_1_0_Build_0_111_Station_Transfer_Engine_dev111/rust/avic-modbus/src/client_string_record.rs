//! Niagara BModbusClientStringRecord lifecycle over Modbus FC20/FC21.
//!
//! The Station owns this state. Transport adapters only queue the returned
//! request and feed the decoded response back into the revision-fenced
//! completion methods; this module never opens sockets or bypasses admission.

use crate::comm_status::NiagaraCommStatus;
use crate::point_data::encode_string_record_bytes;
use crate::protocol::{DecodedResponse, FileRecordReadRequest, FileRecordWriteRequest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientStringRecordError {
    InvalidRecordLength,
    RecordLengthOutOfRange { actual: u16, maximum: u16 },
    WrongFunctionCode { expected: u8, actual: u8 },
    WrongResponseKind,
    ResponseLength { expected: usize, actual: usize },
    EchoMismatch,
    StaleWrite { expected_revision: u64, actual_revision: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientStringRecordWriteIntent {
    pub revision: u64,
    pub request: FileRecordWriteRequest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientStringRecordSnapshot {
    pub file_number: u16,
    pub start_record: u16,
    pub record_length: u16,
    pub input: String,
    pub output: String,
    pub output_bytes: Vec<u8>,
    pub write_on_input_change: bool,
    pub revision: u64,
    pub read_status: NiagaraCommStatus,
    pub write_status: NiagaraCommStatus,
    pub last_successful_read_ms: Option<u64>,
    pub last_failed_read_ms: Option<u64>,
    pub last_successful_write_ms: Option<u64>,
    pub last_failed_write_ms: Option<u64>,
}

/// Rust port of Niagara BModbusClientStringRecord read/write actions and
/// status properties. The Unit ID is supplied by the owning Station device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientStringRecordRuntime {
    pub unit_id: u8,
    pub file_number: u16,
    pub start_record: u16,
    pub record_length: u16,
    pub input: String,
    pub output: String,
    pub output_bytes: Vec<u8>,
    pub padding: Option<Vec<u8>>,
    pub write_on_input_change: bool,
    pub revision: u64,
    pub read_status: NiagaraCommStatus,
    pub write_status: NiagaraCommStatus,
    pub last_successful_read_ms: Option<u64>,
    pub last_failed_read_ms: Option<u64>,
    pub last_successful_write_ms: Option<u64>,
    pub last_failed_write_ms: Option<u64>,
}

impl ClientStringRecordRuntime {
    pub fn new(
        unit_id: u8,
        file_number: u16,
        start_record: u16,
        record_length: u16,
        padding: Option<Vec<u8>>,
        write_on_input_change: bool,
    ) -> Result<Self, ClientStringRecordError> {
        if record_length == 0 { return Err(ClientStringRecordError::InvalidRecordLength); }
        if record_length > 122 {
            return Err(ClientStringRecordError::RecordLengthOutOfRange { actual: record_length, maximum: 122 });
        }
        let output_bytes = vec![0; usize::from(record_length) * 2];
        Ok(Self {
            unit_id, file_number, start_record, record_length,
            input: String::new(), output: String::new(), output_bytes,
            padding, write_on_input_change, revision: 0,
            read_status: NiagaraCommStatus::from_error_code(-3),
            write_status: NiagaraCommStatus::from_error_code(-3),
            last_successful_read_ms: None, last_failed_read_ms: None,
            last_successful_write_ms: None, last_failed_write_ms: None,
        })
    }

    pub fn snapshot(&self) -> ClientStringRecordSnapshot {
        ClientStringRecordSnapshot {
            file_number: self.file_number, start_record: self.start_record,
            record_length: self.record_length, input: self.input.clone(),
            output: self.output.clone(), output_bytes: self.output_bytes.clone(),
            write_on_input_change: self.write_on_input_change, revision: self.revision,
            read_status: self.read_status, write_status: self.write_status,
            last_successful_read_ms: self.last_successful_read_ms,
            last_failed_read_ms: self.last_failed_read_ms,
            last_successful_write_ms: self.last_successful_write_ms,
            last_failed_write_ms: self.last_failed_write_ms,
        }
    }

    pub fn prepare_read(&self) -> FileRecordReadRequest {
        FileRecordReadRequest {
            unit_id: self.unit_id, file_number: self.file_number,
            start_record: self.start_record, record_length: self.record_length,
        }
    }

    pub fn complete_read(
        &mut self, response: &DecodedResponse, now_ms: u64,
    ) -> Result<(), ClientStringRecordError> {
        let data = match response {
            DecodedResponse::FileRecord { function_code: 20, data } => data,
            DecodedResponse::FileRecord { function_code, .. } =>
                return Err(ClientStringRecordError::WrongFunctionCode { expected: 20, actual: *function_code }),
            _ => return Err(ClientStringRecordError::WrongResponseKind),
        };
        let expected = usize::from(self.record_length) * 2;
        if data.len() != expected {
            return Err(ClientStringRecordError::ResponseLength { expected, actual: data.len() });
        }
        self.output_bytes = data.clone();
        self.output = String::from_utf8_lossy(data).trim_end_matches('\0').to_owned();
        self.read_status = NiagaraCommStatus::from_error_code(0);
        self.last_successful_read_ms = Some(now_ms);
        Ok(())
    }

    /// Update the input property and optionally produce Niagara's automatic
    /// write action. Every edit advances revision and fences older ACKs.
    pub fn set_input(
        &mut self, value: impl Into<String>,
    ) -> Option<ClientStringRecordWriteIntent> {
        self.input = value.into();
        self.revision = self.revision.wrapping_add(1);
        if self.write_on_input_change { Some(self.prepare_write()) } else { None }
    }

    /// Explicit Niagara write action; independent of writeOnInputChange.
    pub fn prepare_write(&self) -> ClientStringRecordWriteIntent {
        let data = encode_string_record_bytes(
            self.input.as_bytes(), usize::from(self.record_length), self.padding.as_deref(),
        );
        let request = FileRecordWriteRequest {
            unit_id: self.unit_id, file_number: self.file_number,
            start_record: self.start_record, record_length: self.record_length, data,
        };
        ClientStringRecordWriteIntent { revision: self.revision, request }
    }

    /// Settle only a matching FC21 echo for the exact input revision queued.
    pub fn complete_write(
        &mut self,
        intent: &ClientStringRecordWriteIntent,
        response: &DecodedResponse,
        now_ms: u64,
    ) -> Result<(), ClientStringRecordError> {
        if self.revision != intent.revision {
            return Err(ClientStringRecordError::StaleWrite {
                expected_revision: intent.revision, actual_revision: self.revision,
            });
        }
        let data = match response {
            DecodedResponse::FileRecord { function_code: 21, data } => data,
            DecodedResponse::FileRecord { function_code, .. } =>
                return Err(ClientStringRecordError::WrongFunctionCode { expected: 21, actual: *function_code }),
            _ => return Err(ClientStringRecordError::WrongResponseKind),
        };
        if data != &intent.request.data { return Err(ClientStringRecordError::EchoMismatch); }
        self.output_bytes = data.clone();
        self.output = String::from_utf8_lossy(data).trim_end_matches('\0').to_owned();
        self.write_status = NiagaraCommStatus::from_error_code(0);
        self.last_successful_write_ms = Some(now_ms);
        Ok(())
    }

    pub fn fail_read(&mut self, status: NiagaraCommStatus, now_ms: u64) {
        self.read_status = status;
        self.last_failed_read_ms = Some(now_ms);
    }

    pub fn fail_write(
        &mut self, intent: &ClientStringRecordWriteIntent,
        status: NiagaraCommStatus, now_ms: u64,
    ) -> Result<(), ClientStringRecordError> {
        if self.revision != intent.revision {
            return Err(ClientStringRecordError::StaleWrite {
                expected_revision: intent.revision, actual_revision: self.revision,
            });
        }
        self.write_status = status;
        self.last_failed_write_ms = Some(now_ms);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_string_record_read_updates_output_and_success_timestamp() {
        let mut record = ClientStringRecordRuntime::new(7, 12, 4, 3, None, false).unwrap();
        let response = DecodedResponse::FileRecord {
            function_code: 20, data: b"ABC\0\0\0".to_vec(),
        };
        record.complete_read(&response, 125).unwrap();
        assert_eq!(record.output, "ABC");
        assert_eq!(record.output_bytes, b"ABC\0\0\0");
        assert_eq!(record.last_successful_read_ms, Some(125));
        assert!(record.read_status.is_ok());
    }

    #[test]
    fn client_string_record_input_change_obeys_write_on_change_and_padding() {
        let mut record = ClientStringRecordRuntime::new(
            3, 5, 9, 3, Some(vec![0x41, 0x42]), true,
        ).unwrap();
        let intent = record.set_input("xy").unwrap();
        assert_eq!(intent.revision, 1);
        assert_eq!(intent.request.data, [b'x', b'y', b'A', b'B', b'A', b'B']);
        assert_eq!(intent.request.unit_id, 3);
    }

    #[test]
    fn client_string_record_write_requires_exact_echo_and_current_revision() {
        let mut record = ClientStringRecordRuntime::new(1, 2, 0, 2, None, true).unwrap();
        let intent = record.set_input("OK").unwrap();
        let bad = DecodedResponse::FileRecord { function_code: 21, data: b"NO\0\0".to_vec() };
        assert_eq!(record.complete_write(&intent, &bad, 10), Err(ClientStringRecordError::EchoMismatch));
        let good = DecodedResponse::FileRecord { function_code: 21, data: intent.request.data.clone() };
        record.complete_write(&intent, &good, 11).unwrap();
        assert_eq!(record.output, "OK");
        assert_eq!(record.last_successful_write_ms, Some(11));
    }

    #[test]
    fn stale_client_string_record_ack_cannot_settle_new_input() {
        let mut record = ClientStringRecordRuntime::new(1, 2, 0, 2, None, true).unwrap();
        let old = record.set_input("A").unwrap();
        let _new = record.set_input("B").unwrap();
        let response = DecodedResponse::FileRecord { function_code: 21, data: old.request.data.clone() };
        assert!(matches!(
            record.complete_write(&old, &response, 12),
            Err(ClientStringRecordError::StaleWrite { .. })
        ));
    }

    #[test]
    fn explicit_write_is_available_when_write_on_input_change_is_disabled() {
        let mut record = ClientStringRecordRuntime::new(1, 2, 0, 2, None, false).unwrap();
        assert!(record.set_input("AB").is_none());
        assert_eq!(record.prepare_write().request.data, b"AB");
    }

    #[test]
    fn client_string_record_enforces_fc21_record_length_limit() {
        assert!(matches!(
            ClientStringRecordRuntime::new(1, 1, 0, 123, None, false),
            Err(ClientStringRecordError::RecordLengthOutOfRange { actual: 123, maximum: 122 })
        ));
        assert!(ClientStringRecordRuntime::new(1, 1, 0, 122, None, false).is_ok());
    }

    #[test]
    fn failed_read_and_write_keep_distinct_timestamps_and_statuses() {
        let mut record = ClientStringRecordRuntime::new(1, 2, 0, 2, None, true).unwrap();
        let intent = record.set_input("AB").unwrap();
        record.fail_read(NiagaraCommStatus::from_error_code(9), 20);
        record.fail_write(&intent, NiagaraCommStatus::from_error_code(11), 21).unwrap();
        assert_eq!(record.last_failed_read_ms, Some(20));
        assert_eq!(record.last_failed_write_ms, Some(21));
        assert_eq!(record.read_status.description, crate::comm_status::CommStatusKind::DeviceTimeout);
        assert_eq!(record.write_status.description, crate::comm_status::CommStatusKind::GatewayTargetDeviceFailedToRespond);
    }
}


/// Station-level operation error for the Niagara Client String Record manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientStringRecordManagerError {
    UnknownRecord(u64),
    DuplicateRecord(u64),
    DuplicateOperation(u64),
    RecordBusy(u64),
    UnknownOperation(u64),
    OperationKindMismatch(u64),
    StaleWrite { expected_revision: u64, actual_revision: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingClientStringRecordOperation {
    Read { record_id: u64 },
    Write { record_id: u64, intent: ClientStringRecordWriteIntent },
}

/// Canonical Station registry for Client String Records and their in-flight
/// FC20/FC21 actions. Transport-specific transaction IDs are represented by
/// a Station operation token, so TCP MBAP and serial half-duplex use one
/// completion/timeout/cancellation contract.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientStringRecordManager {
    records: std::collections::BTreeMap<u64, ClientStringRecordRuntime>,
    pending: std::collections::BTreeMap<u64, PendingClientStringRecordOperation>,
}

impl ClientStringRecordManager {
    pub fn insert(
        &mut self,
        record_id: u64,
        record: ClientStringRecordRuntime,
    ) -> Result<(), ClientStringRecordManagerError> {
        if self.records.contains_key(&record_id) {
            return Err(ClientStringRecordManagerError::DuplicateRecord(record_id));
        }
        self.records.insert(record_id, record);
        Ok(())
    }

    pub fn remove(
        &mut self,
        record_id: u64,
    ) -> Result<ClientStringRecordRuntime, ClientStringRecordManagerError> {
        if self.pending.values().any(|operation| match operation {
            PendingClientStringRecordOperation::Read { record_id: pending_id }
            | PendingClientStringRecordOperation::Write { record_id: pending_id, .. } => *pending_id == record_id,
        }) {
            return Err(ClientStringRecordManagerError::RecordBusy(record_id));
        }
        self.records.remove(&record_id)
            .ok_or(ClientStringRecordManagerError::UnknownRecord(record_id))
    }

    pub fn get(&self, record_id: u64) -> Result<&ClientStringRecordRuntime, ClientStringRecordManagerError> {
        self.records.get(&record_id).ok_or(ClientStringRecordManagerError::UnknownRecord(record_id))
    }

    pub fn get_mut(&mut self, record_id: u64) -> Result<&mut ClientStringRecordRuntime, ClientStringRecordManagerError> {
        self.records.get_mut(&record_id).ok_or(ClientStringRecordManagerError::UnknownRecord(record_id))
    }

    pub fn set_input(
        &mut self,
        record_id: u64,
        value: impl Into<String>,
    ) -> Result<Option<ClientStringRecordWriteIntent>, ClientStringRecordManagerError> {
        Ok(self.get_mut(record_id)?.set_input(value))
    }

    pub fn begin_read(
        &mut self,
        operation_id: u64,
        record_id: u64,
    ) -> Result<FileRecordReadRequest, ClientStringRecordManagerError> {
        self.ensure_operation_available(operation_id, record_id)?;
        let request = self.get(record_id)?.prepare_read();
        self.pending.insert(operation_id, PendingClientStringRecordOperation::Read { record_id });
        Ok(request)
    }

    pub fn begin_write(
        &mut self,
        operation_id: u64,
        record_id: u64,
        intent: ClientStringRecordWriteIntent,
    ) -> Result<FileRecordWriteRequest, ClientStringRecordManagerError> {
        self.ensure_operation_available(operation_id, record_id)?;
        let current_revision = self.get(record_id)?.revision;
        if current_revision != intent.revision {
            return Err(ClientStringRecordManagerError::StaleWrite {
                expected_revision: intent.revision,
                actual_revision: current_revision,
            });
        }
        let request = intent.request.clone();
        self.pending.insert(operation_id, PendingClientStringRecordOperation::Write { record_id, intent });
        Ok(request)
    }

    pub fn complete(
        &mut self,
        operation_id: u64,
        response: &DecodedResponse,
        now_ms: u64,
    ) -> Result<(), ClientStringRecordManagerError> {
        let operation = self.pending.get(&operation_id)
            .cloned()
            .ok_or(ClientStringRecordManagerError::UnknownOperation(operation_id))?;
        let result = match operation {
            PendingClientStringRecordOperation::Read { record_id } =>
                self.get_mut(record_id)?.complete_read(response, now_ms)
                    .map_err(|error| match error {
                        ClientStringRecordError::StaleWrite { expected_revision, actual_revision } =>
                            ClientStringRecordManagerError::StaleWrite { expected_revision, actual_revision },
                        _ => ClientStringRecordManagerError::OperationKindMismatch(operation_id),
                    }),
            PendingClientStringRecordOperation::Write { record_id, intent } =>
                self.get_mut(record_id)?.complete_write(&intent, response, now_ms)
                    .map_err(|error| match error {
                        ClientStringRecordError::StaleWrite { expected_revision, actual_revision } =>
                            ClientStringRecordManagerError::StaleWrite { expected_revision, actual_revision },
                        _ => ClientStringRecordManagerError::OperationKindMismatch(operation_id),
                    }),
        };
        result?;
        self.pending.remove(&operation_id);
        Ok(())
    }

    /// Retire a timed-out/failed operation. The caller supplies the mapped
    /// Niagara communication status; read and write status remain independent.
    pub fn fail(
        &mut self,
        operation_id: u64,
        status: NiagaraCommStatus,
        now_ms: u64,
    ) -> Result<(), ClientStringRecordManagerError> {
        let operation = self.pending.get(&operation_id)
            .cloned()
            .ok_or(ClientStringRecordManagerError::UnknownOperation(operation_id))?;
        match operation {
            PendingClientStringRecordOperation::Read { record_id } =>
                self.get_mut(record_id)?.fail_read(status, now_ms),
            PendingClientStringRecordOperation::Write { record_id, intent } =>
                self.get_mut(record_id)?.fail_write(&intent, status, now_ms)
                    .map_err(|error| match error {
                        ClientStringRecordError::StaleWrite { expected_revision, actual_revision } =>
                            ClientStringRecordManagerError::StaleWrite { expected_revision, actual_revision },
                        _ => ClientStringRecordManagerError::OperationKindMismatch(operation_id),
                    })?,
        }
        self.pending.remove(&operation_id);
        Ok(())
    }

    /// Cancellation is used on Stop, device removal, or transport generation
    /// change. It retires tokens without pretending that an I/O operation ACKed.
    pub fn cancel(&mut self, operation_id: u64) -> bool {
        self.pending.remove(&operation_id).is_some()
    }

    pub fn cancel_all(&mut self) -> usize {
        let count = self.pending.len();
        self.pending.clear();
        count
    }

    pub fn pending_operations(&self) -> usize {
        self.pending.len()
    }

    fn ensure_operation_available(
        &self,
        operation_id: u64,
        record_id: u64,
    ) -> Result<(), ClientStringRecordManagerError> {
        if self.pending.contains_key(&operation_id) {
            return Err(ClientStringRecordManagerError::DuplicateOperation(operation_id));
        }
        if !self.records.contains_key(&record_id) {
            return Err(ClientStringRecordManagerError::UnknownRecord(record_id));
        }
        if self.pending.values().any(|operation| match operation {
            PendingClientStringRecordOperation::Read { record_id: pending_id }
            | PendingClientStringRecordOperation::Write { record_id: pending_id, .. } => *pending_id == record_id,
        }) {
            return Err(ClientStringRecordManagerError::RecordBusy(record_id));
        }
        Ok(())
    }
}

#[cfg(test)]
mod manager_tests {
    use super::*;

    fn manager() -> ClientStringRecordManager {
        let mut manager = ClientStringRecordManager::default();
        manager.insert(42, ClientStringRecordRuntime::new(7, 12, 4, 3, None, true).unwrap()).unwrap();
        manager
    }

    #[test]
    fn station_manager_correlates_fc20_completion_to_exact_record() {
        let mut manager = manager();
        let request = manager.begin_read(100, 42).unwrap();
        assert_eq!(request.unit_id, 7);
        assert_eq!(manager.pending_operations(), 1);
        assert_eq!(
            manager.complete(100, &DecodedResponse::FileRecord {
                function_code: 20, data: b"ABC\\0\\0\\0".to_vec(),
            }, 50),
            Ok(())
        );
        let record = manager.get(42).unwrap();
        assert_eq!(record.output, "ABC");
        assert_eq!(record.last_successful_read_ms, Some(50));
        assert_eq!(manager.pending_operations(), 0);
    }

    #[test]
    fn station_manager_fc21_requires_current_revision_and_full_echo() {
        let mut manager = manager();
        let intent = manager.set_input(42, "OK").unwrap().unwrap();
        let request = manager.begin_write(101, 42, intent.clone()).unwrap();
        assert_eq!(request.data, intent.request.data);
        manager.set_input(42, "NO").unwrap();
        let response = DecodedResponse::FileRecord {
            function_code: 21, data: intent.request.data.clone(),
        };
        assert!(matches!(
            manager.complete(101, &response, 60),
            Err(ClientStringRecordManagerError::StaleWrite { .. })
        ));
        assert_eq!(manager.pending_operations(), 1);
        assert!(manager.cancel(101));
    }

    #[test]
    fn station_manager_timeout_and_stop_retire_pending_without_false_ack() {
        let mut manager = manager();
        manager.begin_read(200, 42).unwrap();
        manager.fail(200, NiagaraCommStatus::from_error_code(9), 70).unwrap();
        let record = manager.get(42).unwrap();
        assert_eq!(record.last_failed_read_ms, Some(70));
        assert_eq!(manager.pending_operations(), 0);
        manager.begin_read(201, 42).unwrap();
        assert_eq!(manager.cancel_all(), 1);
        assert_eq!(manager.pending_operations(), 0);
        assert_eq!(manager.get(42).unwrap().last_successful_read_ms, None);
    }

    #[test]
    fn station_manager_prevents_overlapping_operations_and_removal() {
        let mut manager = manager();
        manager.begin_read(300, 42).unwrap();
        assert_eq!(manager.begin_read(301, 42), Err(ClientStringRecordManagerError::RecordBusy(42)));
        assert_eq!(manager.remove(42), Err(ClientStringRecordManagerError::RecordBusy(42)));
        manager.cancel(300);
        assert!(manager.remove(42).is_ok());
    }
}

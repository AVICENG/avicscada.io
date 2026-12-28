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

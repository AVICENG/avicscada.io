//! Niagara Modbus function 07 Read Exception Status request/response.
//! BModbusClientExceptionStatus uses one or two returned status bytes.

use crate::protocol::{calc_lrc, constants, decode_ascii_frame, niagara_crc_value, verify_crc, DecodedResponse, WireError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExceptionStatusValue {
    pub data: u16,
    pub bytes_returned: u8,
}

impl ExceptionStatusValue {
    pub fn status_bit(self, bit: u8) -> Option<bool> {
        if bit > 15 { return None; }
        Some((self.data & (1u16 << bit)) != 0)
    }

    pub fn status_bits(self) -> [bool; 16] {
        std::array::from_fn(|bit| (self.data & (1u16 << bit)) != 0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExceptionStatusRequest {
    pub unit_id: u8,
    pub bytes_returned: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExceptionStatusError {
    InvalidBytesReturned(u8),
    Disabled,
    Wire(WireError),
}

impl From<WireError> for ExceptionStatusError {
    fn from(value: WireError) -> Self { Self::Wire(value) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExceptionStatusChildFlags {
    pub down: bool,
    pub fault: bool,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExceptionStatusRuntime {
    pub enabled: bool,
    /// Niagara BIPollable.pollFrequency (Fast/Normal/Slow).
    pub poll_frequency: crate::poll_scheduler::PollRate,
    /// Parent BIStatus flags copied to the Out and Bit0..Bit15 BStatusValue children.
    pub component_flags: ExceptionStatusChildFlags,
    pub bytes_returned: u8,
    pub value: Option<ExceptionStatusValue>,
    pub status: crate::comm_status::NiagaraCommStatus,
    pub last_success_ms: Option<u64>,
    pub last_failed_ms: Option<u64>,
    pub fault_cause: Option<String>,
}

/// Niagara child-property image for Out and Bit0..Bit15.
///
/// Option values distinguish "not read yet" from a valid all-zero status word.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExceptionStatusChildrenSnapshot {
    pub out: Option<f64>,
    pub bits: Option<[bool; 16]>,
    pub flags: ExceptionStatusChildFlags,
    pub bytes_returned: u8,
}

impl Default for ExceptionStatusRuntime {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_frequency: crate::poll_scheduler::PollRate::Normal,
            component_flags: ExceptionStatusChildFlags::default(),
            bytes_returned: 1,
            value: None,
            status: crate::comm_status::NiagaraCommStatus::from_error_code(-2),
            last_success_ms: None,
            last_failed_ms: None,
            fault_cause: None,
        }
    }
}

impl ExceptionStatusRuntime {
    pub fn request(&self, unit_id: u8) -> Result<ExceptionStatusRequest, ExceptionStatusError> {
        if !self.enabled { return Err(ExceptionStatusError::Disabled); }
        ExceptionStatusRequest::new(unit_id, self.bytes_returned)
    }

    pub fn set_poll_frequency(&mut self, frequency: crate::poll_scheduler::PollRate) {
        self.poll_frequency = frequency;
    }

    /// Niagara changed(enabled) toggles the component BIStatus disabled flag;
    /// it does not overwrite the independent BCommStatus readStatus property.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.component_flags.disabled = !enabled;
    }

    /// Mirror Niagara changed(status): all sixteen bit values and Out inherit
    /// the parent's Down/Fault/Disabled flags without changing their raw values.
    pub fn set_component_status_flags(&mut self, down: bool, fault: bool, disabled: bool) {
        self.component_flags = ExceptionStatusChildFlags { down, fault, disabled };
    }

    pub fn child_status_flags(&self) -> ExceptionStatusChildFlags {
        self.component_flags
    }

    pub fn apply_response(&mut self, response: &DecodedResponse, now_ms: u64) {
        match response {
            DecodedResponse::ExceptionStatus { data, bytes_returned } => {
                self.value = Some(ExceptionStatusValue { data: *data, bytes_returned: *bytes_returned });
                self.status = crate::comm_status::NiagaraCommStatus::from_error_code(0);
                self.last_success_ms = Some(now_ms);
                self.fault_cause = None;
            }
            DecodedResponse::Exception { exception_code, .. } => {
                self.status = crate::comm_status::NiagaraCommStatus::from_error_code(i32::from(*exception_code));
                self.last_failed_ms = Some(now_ms);
                self.fault_cause = Some(format!("Modbus exception {}", exception_code));
            }
            _ => {
                self.status = crate::comm_status::NiagaraCommStatus::from_error_code(-4);
                self.last_failed_ms = Some(now_ms);
                self.fault_cause = Some("Unexpected Modbus response type".to_owned());
            }
        }
    }

    /// Record a Niagara read timeout without discarding the last valid bit image.
    pub fn fail_timeout(&mut self, now_ms: u64) {
        self.status = crate::comm_status::NiagaraCommStatus::from_error_code(9);
        self.last_failed_ms = Some(now_ms);
        self.fault_cause = Some("Modbus exception-status read timed out".to_owned());
    }

    pub fn fail_wire_error(&mut self, error: &WireError) {
        self.status = crate::comm_status::NiagaraCommStatus::from_wire_error(error);
        self.fault_cause = Some(format!("{error:?}"));
    }

    pub fn fail_wire_error_at(&mut self, error: &WireError, now_ms: u64) {
        self.fail_wire_error(error);
        self.last_failed_ms = Some(now_ms);
    }

    /// Record a cancelled/disconnected Station transport without erasing the last good bit image.
    pub fn fail_transport(&mut self, reason: &str) {
        self.status = crate::comm_status::NiagaraCommStatus::from_error_code(-4);
        self.fault_cause = Some(reason.to_owned());
    }

    pub fn fail_transport_at(&mut self, reason: &str, now_ms: u64) {
        self.fail_transport(reason);
        self.last_failed_ms = Some(now_ms);
    }

    pub fn out_value(&self) -> Option<f64> {
        self.value.map(|value| f64::from(value.data))
    }

    pub fn status_bits(&self) -> [bool; 16] {
        self.value.map_or([false; 16], ExceptionStatusValue::status_bits)
    }

    /// Materialize Niagara child values and inherited BIStatus flags atomically.
    pub fn children_snapshot(&self) -> ExceptionStatusChildrenSnapshot {
        ExceptionStatusChildrenSnapshot {
            out: self.out_value(),
            bits: self.value.map(ExceptionStatusValue::status_bits),
            flags: self.child_status_flags(),
            bytes_returned: self.value.map_or(self.bytes_returned, |value| value.bytes_returned),
        }
    }
}

impl ExceptionStatusRequest {
    pub fn new(unit_id: u8, bytes_returned: u8) -> Result<Self, ExceptionStatusError> {
        if !(1..=2).contains(&bytes_returned) {
            return Err(ExceptionStatusError::InvalidBytesReturned(bytes_returned));
        }
        Ok(Self { unit_id, bytes_returned })
    }

    pub fn rtu_response_size(self) -> usize { 4 + usize::from(self.bytes_returned) }

    pub fn encode_rtu(self) -> Vec<u8> {
        let mut frame = vec![self.unit_id, constants::READ_EXCEPTION_STATUS];
        let crc = niagara_crc_value(&frame);
        frame.push((crc >> 8) as u8);
        frame.push(crc as u8);
        frame
    }

    pub fn encode_ascii(self) -> Vec<u8> {
        let mut payload = vec![self.unit_id, constants::READ_EXCEPTION_STATUS];
        payload.push(calc_lrc(&payload));
        let mut frame = Vec::with_capacity(9);
        frame.push(b':');
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        for byte in payload {
            frame.push(HEX[(byte >> 4) as usize]);
            frame.push(HEX[(byte & 0x0f) as usize]);
        }
        frame.extend_from_slice(b"\r\n");
        frame
    }

    pub fn encode_tcp(self, transaction_id: u16) -> Vec<u8> {
        let tid = transaction_id.to_be_bytes();
        vec![tid[0], tid[1], 0, 0, 0, 2, self.unit_id, constants::READ_EXCEPTION_STATUS]
    }

    fn decode_payload(self, payload: &[u8]) -> Result<DecodedResponse, WireError> {
        if payload.len() < 2 { return Err(WireError::FrameTooShort); }
        if payload[0] != self.unit_id {
            return Err(WireError::UnitIdMismatch { expected: self.unit_id, actual: payload[0] });
        }
        if payload[1] == (constants::READ_EXCEPTION_STATUS | constants::ERROR_FUNCTION) {
            if payload.len() != 3 { return Err(WireError::FrameTooShort); }
            return Ok(DecodedResponse::Exception { function_code: constants::READ_EXCEPTION_STATUS, exception_code: payload[2] });
        }
        if payload[1] != constants::READ_EXCEPTION_STATUS {
            return Err(WireError::FunctionCodeMismatch { expected: constants::READ_EXCEPTION_STATUS, actual: payload[1] });
        }
        let expected = 2 + usize::from(self.bytes_returned);
        if payload.len() != expected {
            return Err(WireError::InvalidByteCount { declared: payload.len().saturating_sub(2), actual: usize::from(self.bytes_returned) });
        }
        let data = if self.bytes_returned == 1 {
            u16::from(payload[2])
        } else {
            u16::from_be_bytes([payload[2], payload[3]])
        };
        Ok(DecodedResponse::ExceptionStatus { data, bytes_returned: self.bytes_returned })
    }

    pub fn decode_rtu_response(self, frame: &[u8]) -> Result<DecodedResponse, WireError> {
        if frame.len() < 5 { return Err(WireError::FrameTooShort); }
        if !verify_crc(frame) { return Err(WireError::InvalidCrc); }
        self.decode_payload(&frame[..frame.len()-2])
    }

    pub fn decode_ascii_response(self, frame: &[u8]) -> Result<DecodedResponse, WireError> {
        let payload = decode_ascii_frame(frame)?;
        self.decode_payload(&payload)
    }

    pub fn decode_tcp_response(self, expected_transaction_id: u16, frame: &[u8]) -> Result<DecodedResponse, WireError> {
        if frame.len() < 9 { return Err(WireError::FrameTooShort); }
        let actual_id = u16::from_be_bytes([frame[0], frame[1]]);
        if actual_id != expected_transaction_id {
            return Err(WireError::TransactionIdMismatch { expected: expected_transaction_id, actual: actual_id });
        }
        let protocol_id = u16::from_be_bytes([frame[2], frame[3]]);
        if protocol_id != 0 { return Err(WireError::InvalidMbapProtocolId(protocol_id)); }
        let declared = usize::from(u16::from_be_bytes([frame[4], frame[5]]));
        if declared != frame.len() - 6 {
            return Err(WireError::InvalidMbapLength { declared, actual: frame.len() - 6 });
        }
        self.decode_payload(&frame[6..])
    }
}

#[cfg(test)]
mod niagara_component_status_tests {
    use super::*;

    #[test]
    fn poll_frequency_defaults_to_normal_and_can_be_changed() {
        let mut component = ExceptionStatusRuntime::default();
        assert_eq!(component.poll_frequency, crate::poll_scheduler::PollRate::Normal);
        component.set_poll_frequency(crate::poll_scheduler::PollRate::Fast);
        assert_eq!(component.poll_frequency, crate::poll_scheduler::PollRate::Fast);
    }

    #[test]
    fn status_changed_propagates_down_fault_disabled_flags_to_all_child_values() {
        let mut component = ExceptionStatusRuntime::default();
        component.apply_response(
            &DecodedResponse::ExceptionStatus { data: 0xA55A, bytes_returned: 2 }, 10,
        );
        component.set_component_status_flags(true, true, false);
        assert_eq!(component.child_status_flags(), ExceptionStatusChildFlags {
            down: true, fault: true, disabled: false,
        });
        assert_eq!(component.status_bits(), ExceptionStatusValue { data: 0xA55A, bytes_returned: 2 }.status_bits());
        component.set_enabled(false);
        assert_eq!(component.child_status_flags(), ExceptionStatusChildFlags {
            down: true, fault: true, disabled: true,
        });
    }

    #[test]
    fn child_snapshot_preserves_unread_state_and_inherits_parent_flags() {
        let mut component = ExceptionStatusRuntime::default();
        let unread = component.children_snapshot();
        assert_eq!(unread.out, None);
        assert_eq!(unread.bits, None);
        assert_eq!(unread.flags, ExceptionStatusChildFlags::default());

        component.apply_response(
            &DecodedResponse::ExceptionStatus { data: 0x8001, bytes_returned: 2 }, 42,
        );
        component.set_component_status_flags(true, false, true);
        let snapshot = component.children_snapshot();
        assert_eq!(snapshot.out, Some(32769.0));
        assert_eq!(snapshot.bits, Some(ExceptionStatusValue {
            data: 0x8001, bytes_returned: 2,
        }.status_bits()));
        assert_eq!(snapshot.flags, ExceptionStatusChildFlags {
            down: true, fault: false, disabled: true,
        });
        assert_eq!(snapshot.bytes_returned, 2);
    }

    #[test]
    fn enabled_changed_toggles_component_status_without_overwriting_read_status() {
        let mut component = ExceptionStatusRuntime::default();
        component.apply_response(
            &DecodedResponse::ExceptionStatus { data: 0x0055, bytes_returned: 1 }, 10,
        );
        let read_status = component.status;
        component.set_enabled(false);
        assert!(component.child_status_flags().disabled);
        assert_eq!(component.status, read_status);
        assert_eq!(component.request(1), Err(ExceptionStatusError::Disabled));
        component.set_enabled(true);
        assert!(!component.child_status_flags().disabled);
        assert_eq!(component.status, read_status);
        assert!(component.request(1).is_ok());
    }
}


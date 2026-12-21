//! Typed, bounded command-channel v1 wire contract only.
//! No IPC endpoint, peer authentication, dispatch, or physical write is implemented.
use serde::{Deserialize, Serialize};
pub const COMMAND_CHANNEL_MAJOR: u16 = 1;
pub const COMMAND_CHANNEL_MINOR: u16 = 0;
pub const COMMAND_CHANNEL_MAX_FRAME_BYTES: usize = 64 * 1024;
pub const COMMAND_CHANNEL_MAX_ID_BYTES: usize = 128;
pub const MODBUS_MAX_WRITE_COILS: usize = 1968;
pub const MODBUS_MAX_WRITE_REGISTERS: usize = 123;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProtocolWrite {
    Modbus {
        unit_id: u8,
        function_code: u8,
        address: u16,
        value: ModbusWriteValue,
    },
    BacnetWriteProperty {
        device_instance: u32,
        object_type: u16,
        object_instance: u32,
        property_id: u32,
        array_index: Option<u32>,
        priority: u8,
        value: BacnetWriteValue,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ModbusWriteValue {
    Coil(bool),
    Register(u16),
    Coils(Vec<bool>),
    Registers(Vec<u16>),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum BacnetWriteValue {
    /// BACnet NULL relinquishes the selected Priority_Array slot.
    Null,
    Boolean(bool),
    Signed(i64),
    Unsigned(u64),
    Real(f64),
    Enumerated(u32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandDispatchFrame {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub command_id: String,
    pub correlation_id: String,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub station_id: String,
    pub artifact_id: String,
    pub lease_id: String,
    pub point_id: String,
    pub generation: u64,
    pub fencing_epoch: u64,
    pub deadline_monotonic_ns: u64,
    pub operation: ProtocolWrite,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedCommandBinding {
    pub worker_id: String,
    pub driver_instance_id: String,
    pub station_id: String,
    pub artifact_id: String,
    pub lease_id: String,
    pub generation: u64,
    pub fencing_epoch: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandChannelError {
    InvalidVersion,
    InvalidIdentifier,
    InvalidGenerationOrEpoch,
    DeadlineExpired,
    BindingMismatch,
    InvalidModbusWrite,
    InvalidBacnetWrite,
    ResponseBindingMismatch,
    CommandReplay,
    ReplayCapacityExceeded,
    InvalidDeviceResult,
    FrameTooLarge,
    InvalidJson,
    StreamIo,
}

/// Fail-closed per-session command replay guard. Reserve before any bytes are
/// written: if delivery becomes ambiguous, the same command ID cannot be
/// dispatched again on this session. A full guard refuses new commands.
pub const COMMAND_SESSION_MAX_RESERVED_IDS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandReplayGuard {
    binding: TrustedCommandBinding,
    reserved_command_ids: std::collections::BTreeSet<String>,
    reserved_correlation_ids: std::collections::BTreeSet<String>,
}

impl CommandReplayGuard {
    pub fn new(binding: &TrustedCommandBinding) -> Result<Self, CommandChannelError> {
        if binding.worker_id.is_empty() || binding.generation == 0 || binding.fencing_epoch == 0 {
            return Err(CommandChannelError::InvalidGenerationOrEpoch);
        }
        Ok(Self {
            binding: binding.clone(),
            reserved_command_ids: std::collections::BTreeSet::new(),
            reserved_correlation_ids: std::collections::BTreeSet::new(),
        })
    }

    /// Validate against the current trusted lease/session binding and reserve
    /// the command ID before transport dispatch. Never release on timeout.
    pub fn reserve(
        &mut self,
        frame: &CommandDispatchFrame,
        binding: &TrustedCommandBinding,
        now_ns: u64,
    ) -> Result<(), CommandChannelError> {
        if binding != &self.binding {
            return Err(CommandChannelError::BindingMismatch);
        }
        frame.validate(binding, now_ns)?;
        if self.reserved_command_ids.contains(&frame.command_id)
            || self
                .reserved_correlation_ids
                .contains(&frame.correlation_id)
        {
            return Err(CommandChannelError::CommandReplay);
        }
        if self.reserved_command_ids.len() >= COMMAND_SESSION_MAX_RESERVED_IDS {
            return Err(CommandChannelError::ReplayCapacityExceeded);
        }
        self.reserved_command_ids.insert(frame.command_id.clone());
        self.reserved_correlation_ids
            .insert(frame.correlation_id.clone());
        Ok(())
    }

    pub fn reserved_count(&self) -> usize {
        self.reserved_command_ids.len()
    }
}

impl CommandDispatchFrame {
    pub fn validate(
        &self,
        binding: &TrustedCommandBinding,
        now_ns: u64,
    ) -> Result<(), CommandChannelError> {
        if self.protocol_major != COMMAND_CHANNEL_MAJOR
            || self.protocol_minor > COMMAND_CHANNEL_MINOR
        {
            return Err(CommandChannelError::InvalidVersion);
        }
        for id in [
            &self.command_id,
            &self.correlation_id,
            &self.worker_id,
            &self.driver_instance_id,
            &self.station_id,
            &self.artifact_id,
            &self.lease_id,
            &self.point_id,
        ] {
            if id.is_empty()
                || id.len() > COMMAND_CHANNEL_MAX_ID_BYTES
                || id.bytes().any(|b| b.is_ascii_control())
            {
                return Err(CommandChannelError::InvalidIdentifier);
            }
        }
        if self.generation == 0 || self.fencing_epoch == 0 {
            return Err(CommandChannelError::InvalidGenerationOrEpoch);
        }
        if self.deadline_monotonic_ns <= now_ns {
            return Err(CommandChannelError::DeadlineExpired);
        }
        if self.worker_id != binding.worker_id
            || self.driver_instance_id != binding.driver_instance_id
            || self.station_id != binding.station_id
            || self.artifact_id != binding.artifact_id
            || self.lease_id != binding.lease_id
            || self.generation != binding.generation
            || self.fencing_epoch != binding.fencing_epoch
        {
            return Err(CommandChannelError::BindingMismatch);
        }
        match &self.operation {
            ProtocolWrite::Modbus {
                unit_id,
                function_code,
                value,
                ..
            } => {
                let valid = match (function_code, value) {
                    (5, ModbusWriteValue::Coil(_)) | (6, ModbusWriteValue::Register(_)) => true,
                    (15, ModbusWriteValue::Coils(v)) => {
                        !v.is_empty() && v.len() <= MODBUS_MAX_WRITE_COILS
                    }
                    (16, ModbusWriteValue::Registers(v)) => {
                        !v.is_empty() && v.len() <= MODBUS_MAX_WRITE_REGISTERS
                    }
                    _ => false,
                };
                if *unit_id == 0 || !valid {
                    return Err(CommandChannelError::InvalidModbusWrite);
                }
            }
            ProtocolWrite::BacnetWriteProperty {
                device_instance,
                object_type,
                object_instance,
                property_id,
                array_index,
                priority,
                value,
            } => {
                let value_matches_object = match (object_type, value) {
                    (1 | 2, BacnetWriteValue::Real(value)) => value.is_finite(),
                    (4 | 5, BacnetWriteValue::Boolean(_)) => true,
                    (14 | 19, BacnetWriteValue::Enumerated(value)) => *value > 0,
                    (1 | 2 | 4 | 5 | 14 | 19, BacnetWriteValue::Null) => true,
                    _ => false,
                };
                if *device_instance > 4_194_302
                    || *object_instance > 4_194_302
                    || !matches!(*object_type, 1 | 2 | 4 | 5 | 14 | 19)
                    || *property_id != 85
                    || array_index.is_some()
                    || !(1..=16).contains(priority)
                    || !value_matches_object
                {
                    return Err(CommandChannelError::InvalidBacnetWrite);
                }
            }
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<Vec<u8>, CommandChannelError> {
        let bytes = serde_json::to_vec(self).map_err(|_| CommandChannelError::InvalidJson)?;
        if bytes.is_empty() || bytes.len() > COMMAND_CHANNEL_MAX_FRAME_BYTES {
            return Err(CommandChannelError::FrameTooLarge);
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, CommandChannelError> {
        if bytes.is_empty() || bytes.len() > COMMAND_CHANNEL_MAX_FRAME_BYTES {
            return Err(CommandChannelError::FrameTooLarge);
        }
        serde_json::from_slice(bytes).map_err(|_| CommandChannelError::InvalidJson)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandDeviceResult {
    pub protocol_major: u16,
    pub correlation_id: String,
    pub worker_id: String,
    pub generation: u64,
    pub result: DeviceResultKind,
    pub protocol_status: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceResultKind {
    Ack,
    Nack,
}

impl CommandDeviceResult {
    /// Binds a protocol response to the exact dispatched command. ACK is only
    /// protocol-level evidence; it never confirms physical device readback.
    pub fn validate_for(&self, command: &CommandDispatchFrame) -> Result<(), CommandChannelError> {
        if self.protocol_major != COMMAND_CHANNEL_MAJOR
            || self.correlation_id.is_empty()
            || self.correlation_id.len() > COMMAND_CHANNEL_MAX_ID_BYTES
            || self.worker_id.is_empty()
            || self.worker_id.len() > COMMAND_CHANNEL_MAX_ID_BYTES
            || self
                .protocol_status
                .as_ref()
                .is_some_and(|status| status.len() > 256)
        {
            return Err(CommandChannelError::InvalidDeviceResult);
        }
        if self.correlation_id != command.correlation_id
            || self.worker_id != command.worker_id
            || self.generation != command.generation
        {
            return Err(CommandChannelError::ResponseBindingMismatch);
        }
        Ok(())
    }
}

/// Shared bounded length-prefixed framing for command and result streams.
fn write_bounded_frame<W: std::io::Write>(
    writer: &mut W,
    bytes: &[u8],
) -> Result<(), CommandChannelError> {
    if bytes.is_empty() || bytes.len() > COMMAND_CHANNEL_MAX_FRAME_BYTES {
        return Err(CommandChannelError::FrameTooLarge);
    }
    let length = u32::try_from(bytes.len()).map_err(|_| CommandChannelError::FrameTooLarge)?;
    writer
        .write_all(&length.to_be_bytes())
        .and_then(|_| writer.write_all(bytes))
        .map_err(|_| CommandChannelError::StreamIo)
}

fn read_bounded_frame<R: std::io::Read>(
    reader: &mut R,
) -> Result<Option<Vec<u8>>, CommandChannelError> {
    let mut prefix = [0u8; 4];
    loop {
        match reader.read(&mut prefix[..1]) {
            Ok(0) => return Ok(None),
            Ok(1) => break,
            Ok(_) => unreachable!("one-byte read cannot return more than one byte"),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(CommandChannelError::StreamIo),
        }
    }
    reader
        .read_exact(&mut prefix[1..])
        .map_err(|_| CommandChannelError::StreamIo)?;
    let length = u32::from_be_bytes(prefix) as usize;
    if length == 0 || length > COMMAND_CHANNEL_MAX_FRAME_BYTES {
        return Err(CommandChannelError::FrameTooLarge);
    }
    let mut bytes = vec![0u8; length];
    reader
        .read_exact(&mut bytes)
        .map_err(|_| CommandChannelError::StreamIo)?;
    Ok(Some(bytes))
}

pub fn write_command_frame<W: std::io::Write>(
    writer: &mut W,
    frame: &CommandDispatchFrame,
) -> Result<(), CommandChannelError> {
    write_bounded_frame(writer, &frame.encode()?)
}

pub fn read_command_frame<R: std::io::Read>(
    reader: &mut R,
) -> Result<Option<CommandDispatchFrame>, CommandChannelError> {
    read_bounded_frame(reader)?
        .map(|bytes| CommandDispatchFrame::decode(&bytes))
        .transpose()
}

pub fn write_device_result_frame<W: std::io::Write>(
    writer: &mut W,
    result: &CommandDeviceResult,
) -> Result<(), CommandChannelError> {
    let bytes = serde_json::to_vec(result).map_err(|_| CommandChannelError::InvalidJson)?;
    write_bounded_frame(writer, &bytes)
}

pub fn read_device_result_frame<R: std::io::Read>(
    reader: &mut R,
) -> Result<Option<CommandDeviceResult>, CommandChannelError> {
    read_bounded_frame(reader)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| CommandChannelError::InvalidJson))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn binding() -> TrustedCommandBinding {
        TrustedCommandBinding {
            worker_id: "worker-modbus-1".into(),
            driver_instance_id: "driver-1".into(),
            station_id: "station-1".into(),
            artifact_id: "artifact-9".into(),
            lease_id: "lease-1".into(),
            generation: 7,
            fencing_epoch: 3,
        }
    }
    fn frame(operation: ProtocolWrite) -> CommandDispatchFrame {
        CommandDispatchFrame {
            protocol_major: 1,
            protocol_minor: 0,
            command_id: "cmd-1".into(),
            correlation_id: "corr-1".into(),
            worker_id: "worker-modbus-1".into(),
            driver_instance_id: "driver-1".into(),
            station_id: "station-1".into(),
            artifact_id: "artifact-9".into(),
            lease_id: "lease-1".into(),
            point_id: "ahu.fan.enable".into(),
            generation: 7,
            fencing_epoch: 3,
            deadline_monotonic_ns: 500,
            operation,
        }
    }
    #[test]
    fn command_requires_exact_lease_binding() {
        let mut trusted = binding();
        trusted.lease_id = "lease-other".into();
        let f = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 6,
            address: 17,
            value: ModbusWriteValue::Register(42),
        });
        assert_eq!(
            f.validate(&trusted, 100),
            Err(CommandChannelError::BindingMismatch)
        );
    }

    #[test]
    fn replay_guard_reserves_before_dispatch_and_fails_closed() {
        let trusted = binding();
        let mut guard = CommandReplayGuard::new(&trusted).unwrap();
        let f = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 6,
            address: 17,
            value: ModbusWriteValue::Register(42),
        });
        assert_eq!(guard.reserve(&f, &trusted, 100), Ok(()));
        assert_eq!(guard.reserved_count(), 1);
        assert_eq!(
            guard.reserve(&f, &trusted, 100),
            Err(CommandChannelError::CommandReplay)
        );
        let mut replaced_lease = trusted.clone();
        replaced_lease.lease_id = "lease-replaced".into();
        let mut fresh_command = f.clone();
        fresh_command.command_id = "cmd-new".into();
        fresh_command.correlation_id = "corr-new".into();
        fresh_command.lease_id = replaced_lease.lease_id.clone();
        assert_eq!(
            guard.reserve(&fresh_command, &replaced_lease, 100),
            Err(CommandChannelError::BindingMismatch)
        );

        let mut expired = f.clone();
        expired.command_id = "cmd-expired".into();
        expired.deadline_monotonic_ns = 100;
        assert_eq!(
            guard.reserve(&expired, &trusted, 100),
            Err(CommandChannelError::DeadlineExpired)
        );
        assert_eq!(guard.reserved_count(), 1);
    }

    #[test]
    fn replay_guard_rejects_reused_correlation_id() {
        let trusted = binding();
        let mut guard = CommandReplayGuard::new(&trusted).unwrap();
        let first = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 6,
            address: 17,
            value: ModbusWriteValue::Register(42),
        });
        guard.reserve(&first, &trusted, 100).unwrap();
        let mut second = first.clone();
        second.command_id = "cmd-2".into();
        assert_eq!(
            guard.reserve(&second, &trusted, 100),
            Err(CommandChannelError::CommandReplay)
        );
    }

    #[test]
    fn replay_guard_rejects_capacity_exhaustion_without_eviction() {
        let trusted = binding();
        let mut guard = CommandReplayGuard::new(&trusted).unwrap();
        for index in 0..COMMAND_SESSION_MAX_RESERVED_IDS {
            let mut f = frame(ProtocolWrite::Modbus {
                unit_id: 1,
                function_code: 6,
                address: 17,
                value: ModbusWriteValue::Register(42),
            });
            f.command_id = format!("cmd-{index}");
            f.correlation_id = format!("corr-{index}");
            guard.reserve(&f, &trusted, 100).unwrap();
        }
        let mut next = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 6,
            address: 17,
            value: ModbusWriteValue::Register(42),
        });
        next.command_id = "cmd-over-capacity".into();
        next.correlation_id = "corr-over-capacity".into();
        assert_eq!(
            guard.reserve(&next, &trusted, 100),
            Err(CommandChannelError::ReplayCapacityExceeded)
        );
        assert_eq!(guard.reserved_count(), COMMAND_SESSION_MAX_RESERVED_IDS);
    }

    #[test]
    fn modbus_coil_frame_round_trips_and_binds() {
        let f = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 5,
            address: 17,
            value: ModbusWriteValue::Coil(true),
        });
        let decoded = CommandDispatchFrame::decode(&f.encode().unwrap()).unwrap();
        assert_eq!(decoded, f);
        assert_eq!(decoded.validate(&binding(), 100), Ok(()));
    }
    #[test]
    fn modbus_function_must_match_value_type() {
        let f = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 6,
            address: 17,
            value: ModbusWriteValue::Coil(true),
        });
        assert_eq!(
            f.validate(&binding(), 100),
            Err(CommandChannelError::InvalidModbusWrite)
        );
    }
    #[test]
    fn modbus_register_batch_is_bounded() {
        let f = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 16,
            address: 0,
            value: ModbusWriteValue::Registers(vec![0; MODBUS_MAX_WRITE_REGISTERS + 1]),
        });
        assert_eq!(
            f.validate(&binding(), 100),
            Err(CommandChannelError::InvalidModbusWrite)
        );
    }
    #[test]
    fn bacnet_priority_and_finite_real_are_required() {
        let f = frame(ProtocolWrite::BacnetWriteProperty {
            device_instance: 10,
            object_type: 2,
            object_instance: 3,
            property_id: 85,
            array_index: None,
            priority: 0,
            value: BacnetWriteValue::Real(22.5),
        });
        assert_eq!(
            f.validate(&binding(), 100),
            Err(CommandChannelError::InvalidBacnetWrite)
        );
        let f = frame(ProtocolWrite::BacnetWriteProperty {
            device_instance: 10,
            object_type: 2,
            object_instance: 3,
            property_id: 85,
            array_index: None,
            priority: 8,
            value: BacnetWriteValue::Real(f64::NAN),
        });
        assert_eq!(
            f.validate(&binding(), 100),
            Err(CommandChannelError::InvalidBacnetWrite)
        );
    }
    #[test]
    fn bacnet_write_rejects_nonmatching_present_value_application_tags() {
        let f = frame(ProtocolWrite::BacnetWriteProperty {
            device_instance: 10,
            object_type: 19,
            object_instance: 3,
            property_id: 85,
            array_index: None,
            priority: 8,
            value: BacnetWriteValue::Unsigned(2),
        });
        assert_eq!(
            f.validate(&binding(), 100),
            Err(CommandChannelError::InvalidBacnetWrite)
        );
    }
    #[test]
    fn bacnet_multistate_present_value_rejects_zero_state() {
        let f = frame(ProtocolWrite::BacnetWriteProperty {
            device_instance: 10,
            object_type: 19,
            object_instance: 3,
            property_id: 85,
            array_index: None,
            priority: 8,
            value: BacnetWriteValue::Enumerated(0),
        });
        assert_eq!(
            f.validate(&binding(), 100),
            Err(CommandChannelError::InvalidBacnetWrite)
        );
    }
    #[test]
    fn bacnet_null_is_a_valid_priority_array_relinquish_value() {
        let f = frame(ProtocolWrite::BacnetWriteProperty {
            device_instance: 10,
            object_type: 2,
            object_instance: 3,
            property_id: 85,
            array_index: None,
            priority: 8,
            value: BacnetWriteValue::Null,
        });
        assert_eq!(f.validate(&binding(), 100), Ok(()));
        let encoded = f.encode().unwrap();
        let decoded = CommandDispatchFrame::decode(&encoded).unwrap();
        assert_eq!(decoded, f);
    }
    #[test]
    fn stale_deadline_and_wrong_generation_fail_closed() {
        let f = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 6,
            address: 17,
            value: ModbusWriteValue::Register(42),
        });
        assert_eq!(
            f.validate(&binding(), 500),
            Err(CommandChannelError::DeadlineExpired)
        );
        let mut stale = f;
        stale.generation = 6;
        assert_eq!(
            stale.validate(&binding(), 100),
            Err(CommandChannelError::BindingMismatch)
        );
    }
    #[test]
    fn device_ack_must_match_command_correlation_worker_and_generation() {
        let command = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 6,
            address: 17,
            value: ModbusWriteValue::Register(42),
        });
        let ack = CommandDeviceResult {
            protocol_major: COMMAND_CHANNEL_MAJOR,
            correlation_id: command.correlation_id.clone(),
            worker_id: command.worker_id.clone(),
            generation: command.generation,
            result: DeviceResultKind::Ack,
            protocol_status: Some("modbus_write_response".into()),
        };
        assert_eq!(ack.validate_for(&command), Ok(()));
        let mut foreign = ack;
        foreign.generation -= 1;
        assert_eq!(
            foreign.validate_for(&command),
            Err(CommandChannelError::ResponseBindingMismatch)
        );
    }

    #[test]
    fn command_and_result_stream_frames_round_trip() {
        let command = frame(ProtocolWrite::Modbus {
            unit_id: 1,
            function_code: 6,
            address: 17,
            value: ModbusWriteValue::Register(42),
        });
        let mut wire = Vec::new();
        write_command_frame(&mut wire, &command).unwrap();
        let mut input = std::io::Cursor::new(wire);
        assert_eq!(
            read_command_frame(&mut input).unwrap(),
            Some(command.clone())
        );
        assert_eq!(read_command_frame(&mut input).unwrap(), None);

        let result = CommandDeviceResult {
            protocol_major: COMMAND_CHANNEL_MAJOR,
            correlation_id: command.correlation_id.clone(),
            worker_id: command.worker_id.clone(),
            generation: command.generation,
            result: DeviceResultKind::Ack,
            protocol_status: None,
        };
        let mut wire = Vec::new();
        write_device_result_frame(&mut wire, &result).unwrap();
        let mut input = std::io::Cursor::new(wire);
        assert_eq!(read_device_result_frame(&mut input).unwrap(), Some(result));
    }

    #[test]
    fn command_stream_rejects_zero_oversized_and_truncated_frames() {
        for bytes in [vec![0, 0, 0, 0], vec![0, 1, 0, 1]] {
            let mut input = std::io::Cursor::new(bytes);
            assert!(read_command_frame(&mut input).is_err());
        }
        let mut input = std::io::Cursor::new(vec![0, 0, 0, 8, b'{']);
        assert_eq!(
            read_command_frame(&mut input),
            Err(CommandChannelError::StreamIo)
        );
    }

    #[test]
    fn unknown_json_fields_are_rejected() {
        assert_eq!(
            CommandDispatchFrame::decode(br#"{"protocol_major":1,"unexpected":true}"#),
            Err(CommandChannelError::InvalidJson)
        );
    }
}

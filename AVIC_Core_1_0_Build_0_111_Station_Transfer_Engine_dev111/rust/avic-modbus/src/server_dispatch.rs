//! Niagara Modbus server request dispatcher.
//!
//! Converts validated Modbus request PDUs into register-memory reads or
//! Station-admitted writes. This is the single server dispatch path for TCP,
//! RTU and ASCII after transport framing has been removed.

use crate::protocol::constants;
use crate::server::{ServerDeviceMemory, ServerMemoryError};
use crate::station_bridge::{BridgeError, StationCommandAdmission, StationModbusBridge};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerDispatchError {
    MalformedRequest,
    UnsupportedFunction(u8),
    Memory(ServerMemoryError),
    Station(BridgeError),
}

impl From<ServerMemoryError> for ServerDispatchError {
    fn from(value: ServerMemoryError) -> Self { Self::Memory(value) }
}
impl From<BridgeError> for ServerDispatchError {
    fn from(value: BridgeError) -> Self { Self::Station(value) }
}

impl ServerDispatchError {
    pub const fn exception_code(&self) -> u8 {
        match self {
            Self::MalformedRequest => 3,
            Self::UnsupportedFunction(_) => 1,
            Self::Memory(error) => error.modbus_exception_code(),
            Self::Station(error) => error.modbus_exception_code(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerDispatchResult {
    Read { function_code: u8, data: Vec<u8> },
    WriteEcho { function_code: u8, address: u16, value_or_quantity: u16 },
    Raw { function_code: u8, data: Vec<u8> },
    Exception { function_code: u8, exception_code: u8 },
}

impl ServerDispatchResult {
    /// Encode unit/function/data PDU payload for RTU/ASCII or MBAP transport.
    pub fn encode_payload(&self, unit_id: u8) -> Vec<u8> {
        match self {
            Self::Read { function_code, data } => {
                let mut out = vec![unit_id, *function_code, data.len() as u8];
                out.extend_from_slice(data);
                out
            }
            Self::WriteEcho { function_code, address, value_or_quantity } => {
                let mut out = vec![unit_id, *function_code];
                out.extend_from_slice(&address.to_be_bytes());
                out.extend_from_slice(&value_or_quantity.to_be_bytes());
                out
            }
            Self::Raw { function_code, data } => { let mut out = vec![unit_id, *function_code]; out.extend_from_slice(data); out },
            Self::Exception { function_code, exception_code } =>
                vec![unit_id, function_code | constants::ERROR_FUNCTION, *exception_code],
        }
    }
}

/// Dispatch one request body (unit, function, address, quantity/data) against
/// the configured device memory. Remote writes must pass Station admission.
pub fn dispatch_server_request(
    request: &[u8],
    memory: &mut ServerDeviceMemory,
    bridge: &StationModbusBridge,
    admission: &mut impl StationCommandAdmission,
) -> ServerDispatchResult {
    let _unit = request.first().copied().unwrap_or(0);
    let function = request.get(1).copied().unwrap_or(0);
    let result = dispatch_inner(request, memory, bridge, admission);
    match result {
        Ok(result) => result,
        Err(error) => ServerDispatchResult::Exception {
            function_code: function,
            exception_code: error.exception_code(),
        },
    }
}

/// Route a request to the Niagara server device selected by Unit ID.
/// Unknown or disabled devices are silent, matching BModbusTcpSlaveNetwork's
/// findModbusDevice/disabled-device behavior.
pub fn dispatch_server_request_for_unit(
    request: &[u8],
    device: &mut crate::server_units::ServerUnitDevice,
    admission: &mut impl StationCommandAdmission,
) -> Option<ServerDispatchResult> {
    if request.len() < 2 || request[0] != device.unit_id || !device.enabled {
        return None;
    }
    Some(dispatch_server_request(request, &mut device.memory, &device.bridge, admission))
}

fn dispatch_inner(
    request: &[u8],
    memory: &mut ServerDeviceMemory,
    bridge: &StationModbusBridge,
    admission: &mut impl StationCommandAdmission,
) -> Result<ServerDispatchResult, ServerDispatchError> {
    if request.len() < 6 { return Err(ServerDispatchError::MalformedRequest); }
    let function = request[1];
    let address = u16::from_be_bytes([request[2], request[3]]);
    let quantity_or_value = u16::from_be_bytes([request[4], request[5]]);
    let address32 = u32::from(address);
    match function {
        constants::READ_COIL_STATUS | constants::READ_INPUT_STATUS
        | constants::READ_HOLDING_REGISTER | constants::READ_INPUT_REGISTER => {
            if request.len() != 6 || quantity_or_value == 0 {
                return Err(ServerDispatchError::MalformedRequest);
            }
            let data = match function {
                constants::READ_COIL_STATUS => memory.read_coils(address32, quantity_or_value)?,
                constants::READ_INPUT_STATUS => memory.read_discrete_inputs(address32, quantity_or_value)?,
                constants::READ_HOLDING_REGISTER => memory.read_holding_registers(address32, quantity_or_value)?,
                _ => memory.read_input_registers(address32, quantity_or_value)?,
            };
            Ok(ServerDispatchResult::Read { function_code: function, data })
        }
        constants::FORCE_SINGLE_COIL => {
            if request.len() != 6 || !matches!(quantity_or_value, 0x0000 | 0xff00) {
                return Err(ServerDispatchError::MalformedRequest);
            }
            bridge.admit_server_write(function, address32, 1, &quantity_or_value.to_be_bytes(), admission)?;
            Ok(ServerDispatchResult::WriteEcho { function_code: function, address, value_or_quantity: quantity_or_value })
        }
        constants::PRESET_SINGLE_REGISTER => {
            if request.len() != 6 { return Err(ServerDispatchError::MalformedRequest); }
            bridge.admit_server_write(function, address32, 1, &quantity_or_value.to_be_bytes(), admission)?;
            Ok(ServerDispatchResult::WriteEcho { function_code: function, address, value_or_quantity: quantity_or_value })
        }
        constants::FORCE_MULTIPLE_COILS | constants::PRESET_MULTIPLE_REGISTER => {
            if request.len() < 7 { return Err(ServerDispatchError::MalformedRequest); }
            let byte_count = usize::from(request[6]);
            if request.len() != 7 + byte_count || quantity_or_value == 0 {
                return Err(ServerDispatchError::MalformedRequest);
            }
            let data = &request[7..];
            let expected = if function == constants::FORCE_MULTIPLE_COILS {
                usize::from(quantity_or_value).div_ceil(8)
            } else {
                usize::from(quantity_or_value) * 2
            };
            if byte_count != expected { return Err(ServerDispatchError::MalformedRequest); }
            bridge.admit_server_write(function, address32, quantity_or_value, data, admission)?;
            Ok(ServerDispatchResult::WriteEcho { function_code: function, address, value_or_quantity: quantity_or_value })
        }
        // FC23 Read/Write Multiple Registers. The Station adapter must
        // commit the write and return the read range from one atomic transaction;
        // the dispatcher never fabricates readback from a stale memory mirror.
        constants::WRITE_READ_REGISTER => {
            if request.len() < 11 { return Err(ServerDispatchError::MalformedRequest); }
            let read_address = u32::from(u16::from_be_bytes([request[2], request[3]]));
            let read_quantity = u16::from_be_bytes([request[4], request[5]]);
            let write_address = u32::from(u16::from_be_bytes([request[6], request[7]]));
            let write_quantity = u16::from_be_bytes([request[8], request[9]]);
            let byte_count = usize::from(request[10]);
            if read_quantity == 0 || read_quantity > 125
                || write_quantity == 0 || write_quantity > 121
                || byte_count != usize::from(write_quantity) * 2
                || request.len() != 11 + byte_count
            {
                return Err(ServerDispatchError::MalformedRequest);
            }
            let readback = bridge.admit_server_write_read(
                write_address, write_quantity, &request[11..],
                read_address, read_quantity, admission,
            )?;
            Ok(ServerDispatchResult::Read {
                function_code: function,
                data: readback,
            })
        }
        // FC22 Mask Write Register. The Station command owner performs the
        // read/modify/write atomically against the current point value; never
        // derive a physical command from the potentially stale server image.
        // The response echoes the two masks, not the merged register value.
        0x16 => {
            if request.len() != 8 { return Err(ServerDispatchError::MalformedRequest); }
            let and_mask = u16::from_be_bytes([request[4], request[5]]);
            let or_mask = u16::from_be_bytes([request[6], request[7]]);
            bridge.admit_server_mask_write(address32, and_mask, or_mask, admission)?;
            Ok(ServerDispatchResult::Raw { function_code: function, data: request[2..8].to_vec() })
        }
        constants::READ_FILE_RECORD => {
            let byte_count = usize::from(request[2]);
            if byte_count == 0 || byte_count > 245 || request.len() != 3 + byte_count || byte_count % 7 != 0 { return Err(ServerDispatchError::MalformedRequest); }
            let mut cursor = 3usize;
            let mut response_data = Vec::new();
            while cursor < request.len() {
                if request[cursor] != 6 || cursor + 7 > request.len() { return Err(ServerDispatchError::MalformedRequest); }
                let file = u16::from_be_bytes([request[cursor + 1], request[cursor + 2]]);
                let start = u16::from_be_bytes([request[cursor + 3], request[cursor + 4]]);
                let count = u16::from_be_bytes([request[cursor + 5], request[cursor + 6]]);
                if count == 0 || count > 125 { return Err(ServerDispatchError::MalformedRequest); }
                let bytes = memory.read_file_records(file, start, count)?;
                let sub_len = u8::try_from(bytes.len() + 1).map_err(|_| ServerDispatchError::MalformedRequest)?;
                response_data.push(sub_len); response_data.push(6); response_data.extend_from_slice(&bytes);
                cursor += 7;
            }
            // Modbus File Record response byte-count is limited to 250 bytes.
            if response_data.len() > 250 { return Err(ServerDispatchError::MalformedRequest); }
            Ok(ServerDispatchResult::Read { function_code: function, data: response_data })
        }
        constants::WRITE_FILE_RECORD => {
            let byte_count = usize::from(request[2]);
            if !(9..=245).contains(&byte_count) || request.len() != 3 + byte_count { return Err(ServerDispatchError::MalformedRequest); }
            let mut cursor = 3usize;
            let mut writes: Vec<(u16, u16, Vec<u8>)> = Vec::new();
            while cursor < request.len() {
                if request[cursor] != 6 || cursor + 7 > request.len() { return Err(ServerDispatchError::MalformedRequest); }
                let file = u16::from_be_bytes([request[cursor + 1], request[cursor + 2]]);
                let start = u16::from_be_bytes([request[cursor + 3], request[cursor + 4]]);
                let count = u16::from_be_bytes([request[cursor + 5], request[cursor + 6]]);
                if count == 0 || count > 122 { return Err(ServerDispatchError::MalformedRequest); }
                let data_len = usize::from(count).checked_mul(2).ok_or(ServerDispatchError::MalformedRequest)?;
                let data_start = cursor + 7;
                let data_end = data_start.checked_add(data_len).ok_or(ServerDispatchError::MalformedRequest)?;
                if count == 0 || data_end > request.len() { return Err(ServerDispatchError::MalformedRequest); }
                writes.push((file, start, request[data_start..data_end].to_vec()));
                cursor = data_end;
            }
            if cursor != request.len() || writes.is_empty() { return Err(ServerDispatchError::MalformedRequest); }
            // Stage every subrequest against a private copy first. Niagara
            // resolves each subrequest to one BModbusServerStringRecord and
            // mutates its BBlob only when the complete requested range belongs
            // to that record. No prefix is committed if a later record fails.
            let mut staged_memory = memory.clone();
            for (file, start, data) in &writes {
                if data.len() % 2 != 0 { return Err(ServerDispatchError::MalformedRequest); }
                let count = u16::try_from(data.len() / 2)
                    .map_err(|_| ServerDispatchError::MalformedRequest)?;
                staged_memory.write_file_records(*file, *start, count, data)?;
            }
            // Station admission is the commit gate: rights, LEASE -> ARB ->
            // VALID and audit must succeed before the staged file image is
            // made visible to subsequent FC20 reads.
            admission.admit_file_record_writes(&writes)
                .map_err(|error| ServerDispatchError::Station(BridgeError::StationAdmission(error)))?;
            *memory = staged_memory;
            Ok(ServerDispatchResult::Raw { function_code: function, data: request[2..].to_vec() })
        }
        other => Err(ServerDispatchError::UnsupportedFunction(other)),
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::enums::{DataByteOrder, RegisterKind};
    use crate::point_data::NiagaraDataType;
    use crate::server::{RegisterRangeEntry, RegisterRangeTable, ServerFileRecord};
    use crate::server_points::{ServerPointBinding, ServerPointKind};
    use crate::station_bridge::StationModbusBridge;

    #[derive(Default)]
    struct RecordingAdmission {
        commands: Vec<(u64, Vec<u8>)>,
        fail: bool,
        write_readback: Vec<u8>,
        file_writes: Vec<(u16, u16, Vec<u8>)>,
    }

    impl StationCommandAdmission for RecordingAdmission {
        fn admit_and_execute(&mut self, point_id: u64, value: &[u8]) -> Result<(), String> {
            if self.fail { return Err("rejected".into()); }
            self.commands.push((point_id, value.to_vec()));
            Ok(())
        }

        fn admit_and_execute_batch(&mut self, commands: &[(u64, Vec<u8>)]) -> Result<(), String> {
            if self.fail { return Err("rejected".into()); }
            self.commands.extend_from_slice(commands);
            Ok(())
        }

        fn admit_write_read_batch(
            &mut self,
            commands: &[(u64, Vec<u8>)],
            _read_address: u32,
            _read_quantity: u16,
        ) -> Result<Vec<u8>, String> {
            if self.fail { return Err("rejected".into()); }
            self.commands.extend_from_slice(commands);
            Ok(self.write_readback.clone())
        }

        fn admit_file_record_writes(&mut self, writes: &[(u16, u16, Vec<u8>)]) -> Result<(), String> {
            if self.fail { return Err("rejected".into()); }
            self.file_writes.extend_from_slice(writes);
            Ok(())
        }

        fn admit_mask_write(
            &mut self,
            point_id: u64,
            and_mask: u16,
            or_mask: u16,
        ) -> Result<(), String> {
            if self.fail { return Err("rejected".into()); }
            // The fixture models the Station's atomic read/modify/write result.
            let current = 0x1234u16;
            let merged = (current & and_mask) | (or_mask & !and_mask);
            self.commands.push((point_id, merged.to_be_bytes().to_vec()));
            Ok(())
        }
    }

    fn one_register_memory() -> ServerDeviceMemory {
        let mut holding = RegisterRangeTable::default();
        holding.add_range(RegisterRangeEntry { starting_address_offset: 1, size: 1, ..RegisterRangeEntry::default() });
        ServerDeviceMemory::from_ranges(
            holding,
            RegisterRangeTable::default(),
            RegisterRangeTable::default(),
            RegisterRangeTable::default(),
        )
    }

    fn one_register_bridge() -> StationModbusBridge {
        StationModbusBridge::new(&[ServerPointBinding {
            station_point_id: 77,
            data_address: 0,
            kind: ServerPointKind::Numeric {
                data_type: NiagaraDataType::Integer,
                register: RegisterKind::HoldingRegister,
            },
            byte_order: DataByteOrder::Order1032,
            enabled: true,
        }]).unwrap()
    }

    #[test]
    fn fc23_uses_atomic_station_write_and_readback_contract() {
        let mut memory = one_register_memory();
        memory.write_holding_registers(0, &0x1234u16.to_be_bytes()).unwrap();
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission {
            write_readback: vec![0xca, 0xfe],
            ..RecordingAdmission::default()
        };
        let request = [1, 23, 0, 0, 0, 1, 0, 0, 0, 1, 2, 0x56, 0x78];
        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Read {
            function_code: 23,
            data: vec![0xca, 0xfe],
        });
        assert_eq!(admission.commands, vec![(77, vec![0x56, 0x78])]);
        // FC23 readback is returned by the atomic Station transaction, not the
        // stale server memory image.
        assert_eq!(memory.read_holding_registers(0, 1).unwrap(), [0x99, 0x99]);
    }

    #[test]
    fn fc23_station_rejection_never_returns_a_successful_readback() {
        let mut memory = one_register_memory();
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission { fail: true, ..RecordingAdmission::default() };
        let request = [1, 23, 0, 0, 0, 1, 0, 0, 0, 1, 2, 0x56, 0x78];
        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Exception {
            function_code: 23,
            exception_code: 4,
        });
        assert!(admission.commands.is_empty());
    }

    #[test]
    fn fc23_rejects_bad_byte_count_before_station_admission() {
        let mut memory = one_register_memory();
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission::default();
        let request = [1, 23, 0, 0, 0, 1, 0, 0, 0, 1, 1, 0x56];
        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Exception {
            function_code: 23,
            exception_code: 3,
        });
        assert!(admission.commands.is_empty());
    }

    #[test]
    fn fc22_applies_and_or_masks_and_admits_station_write() {
        let mut memory = one_register_memory();
        memory.write_holding_registers(0, &0x1234u16.to_be_bytes()).unwrap();
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission::default();
        // The Station fixture reads 0x1234, preserves the low byte and
        // replaces the high byte; local server memory is deliberately stale.
        let request = [1, 0x16, 0, 0, 0, 0xff, 0xab, 0];
        memory.write_holding_registers(0, &0x9999u16.to_be_bytes()).unwrap();
        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Raw {
            function_code: 0x16,
            data: request[2..].to_vec(),
        });
        assert_eq!(admission.commands, vec![(77, vec![0xab, 0x34])]);
        // The Modbus server image is read-only to remote writes; only Station admission is invoked.
        assert_eq!(memory.read_holding_registers(0, 1).unwrap(), [0x12, 0x34]);
    }

    #[test]
    fn fc22_station_rejection_returns_exception_and_does_not_acknowledge() {
        let mut memory = one_register_memory();
        memory.write_holding_registers(0, &0x1234u16.to_be_bytes()).unwrap();
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission { fail: true, ..RecordingAdmission::default() };
        let request = [1, 0x16, 0, 0, 0xff, 0xff, 0, 0];
        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Exception { function_code: 0x16, exception_code: 4 });
        assert!(admission.commands.is_empty());
        assert_eq!(memory.read_holding_registers(0, 1).unwrap(), [0x12, 0x34]);
    }

    #[test]
    fn fc22_rejects_truncated_masks_before_station_admission() {
        let mut memory = one_register_memory();
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission::default();
        let result = dispatch_server_request(&[1, 0x16, 0, 0, 0xff, 0xff, 0], &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Exception { function_code: 0x16, exception_code: 3 });
        assert!(admission.commands.is_empty());
    }

    #[test]
    fn fc22_unmapped_station_address_is_rejected_without_admission() {
        let mut memory = one_register_memory();
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission::default();
        let request = [1, 0x16, 0, 1, 0xff, 0xff, 0, 0];
        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Exception {
            function_code: 0x16,
            exception_code: 4,
        });
        assert!(admission.commands.is_empty());
    }

    #[test]
    fn fc22_does_not_fall_back_to_non_atomic_station_write_contract() {
        struct LegacyAdmission;
        impl StationCommandAdmission for LegacyAdmission {
            fn admit_and_execute(&mut self, _point_id: u64, _value: &[u8]) -> Result<(), String> {
                Ok(())
            }
        }

        let mut memory = one_register_memory();
        let bridge = one_register_bridge();
        let mut admission = LegacyAdmission;
        let request = [1, 0x16, 0, 0, 0, 0xff, 0xab, 0];
        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Exception {
            function_code: 0x16,
            exception_code: 4,
        });
    }
    #[test]
    fn fc20_reads_multiple_file_record_subrequest_bytes_from_station_image() {
        let mut memory = ServerDeviceMemory::default();
        memory.file_records.push(ServerFileRecord {
            file_number: 1,
            start_record: 0,
            bytes: vec![0x11, 0x22, 0x33, 0x44],
        });
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission::default();
        let request = [1, 20, 7, 6, 0, 1, 0, 0, 0, 2];

        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Read {
            function_code: 20,
            data: vec![5, 6, 0x11, 0x22, 0x33, 0x44],
        });
        assert!(admission.file_writes.is_empty());
    }

    #[test]
    fn fc21_commits_file_record_image_only_after_station_batch_admission() {
        let mut memory = ServerDeviceMemory::default();
        memory.file_records.push(ServerFileRecord {
            file_number: 1,
            start_record: 0,
            bytes: vec![0x11, 0x22, 0x33, 0x44],
        });
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission::default();
        let request = [1, 21, 11, 6, 0, 1, 0, 0, 0, 2, 0xaa, 0xbb, 0xcc, 0xdd];

        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Raw {
            function_code: 21,
            data: request[2..].to_vec(),
        });
        assert_eq!(admission.file_writes, vec![(1, 0, vec![0xaa, 0xbb, 0xcc, 0xdd])]);
        assert_eq!(memory.read_file_records(1, 0, 2).unwrap(), [0xaa, 0xbb, 0xcc, 0xdd]);
    }

    #[test]
    fn fc21_station_rejection_keeps_file_record_image_unchanged() {
        let mut memory = ServerDeviceMemory::default();
        memory.file_records.push(ServerFileRecord {
            file_number: 1,
            start_record: 0,
            bytes: vec![0x11, 0x22],
        });
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission { fail: true, ..RecordingAdmission::default() };
        let request = [1, 21, 9, 6, 0, 1, 0, 0, 0, 1, 0xaa, 0xbb];

        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Exception {
            function_code: 21,
            exception_code: 4,
        });
        assert!(admission.file_writes.is_empty());
        assert_eq!(memory.read_file_records(1, 0, 1).unwrap(), [0x11, 0x22]);
    }

    #[test]
    fn fc21_later_invalid_subrequest_does_not_partially_commit_earlier_records() {
        let mut memory = ServerDeviceMemory::default();
        memory.file_records.push(ServerFileRecord {
            file_number: 1,
            start_record: 0,
            bytes: vec![0x11, 0x22],
        });
        let bridge = one_register_bridge();
        let mut admission = RecordingAdmission::default();
        // First subrequest is valid; second targets an absent file number.
        let request = [
            1, 21, 18,
            6, 0, 1, 0, 0, 0, 1, 0xaa, 0xbb,
            6, 0, 2, 0, 0, 0, 1, 0xcc, 0xdd,
        ];

        let result = dispatch_server_request(&request, &mut memory, &bridge, &mut admission);

        assert_eq!(result, ServerDispatchResult::Exception {
            function_code: 21,
            exception_code: 2,
        });
        assert!(admission.file_writes.is_empty());
        assert_eq!(memory.read_file_records(1, 0, 1).unwrap(), [0x11, 0x22]);
    }

}

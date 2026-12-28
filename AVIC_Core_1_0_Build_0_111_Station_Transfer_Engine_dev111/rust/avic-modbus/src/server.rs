//! Niagara Modbus server register-range contracts.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistedDataError {
    MissingRegisterByte(i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterRangeEntry {
    pub enabled: bool,
    pub critical_data: bool,
    pub starting_address_offset: i32,
    pub size: i32,
}

impl Default for RegisterRangeEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            critical_data: false,
            starting_address_offset: 1,
            size: 64,
        }
    }
}

impl RegisterRangeEntry {
    pub fn contains_address(&self, address: i32) -> bool {
        if !self.enabled || self.size == 0 {
            return false;
        }
        let end_inclusive = self
            .starting_address_offset
            .wrapping_add(self.size)
            .wrapping_sub(1);
        address >= self.starting_address_offset && address <= end_inclusive
    }

    /// Mirrors BModbusRegisterRangeEntry.setPersistedData(IntHashMap, boolean).
    /// `register_data` selects raw two-byte register values; false selects the
    /// one-byte-per-coil Boolean image. The Niagara criticalData property only
    /// controls the persistence flags, not this byte layout.
    pub fn encode_persisted_data(
        &self,
        values: &BTreeMap<i32, u8>,
        register_data: bool,
    ) -> Result<Vec<u8>, PersistedDataError> {
        let start = self.starting_address_offset.wrapping_sub(1);
        let mut bytes = Vec::with_capacity(
            self.size.max(0) as usize * if register_data { 2 } else { 1 },
        );
        for index in 0..self.size.max(0) {
            let register_index = start.wrapping_add(index);
            if register_data {
                let key = register_index.wrapping_mul(2);
                let high = values
                    .get(&key)
                    .copied()
                    .ok_or(PersistedDataError::MissingRegisterByte(key))?;
                let low_key = key.wrapping_add(1);
                let low = values
                    .get(&low_key)
                    .copied()
                    .ok_or(PersistedDataError::MissingRegisterByte(low_key))?;
                bytes.push(high);
                bytes.push(low);
            } else {
                bytes.push(if values.get(&register_index).copied().unwrap_or(0) != 0 {
                    0xff
                } else {
                    0
                });
            }
        }
        Ok(bytes)
    }

    /// Niagara maps the configured 1-based offset range to zero-based register
    /// image indexes: offset-1 through offset+size-2.
    pub fn zero_based_addresses(&self) -> impl Iterator<Item = i32> + '_ {
        let start = self.starting_address_offset.wrapping_sub(1);
        let end_exclusive = start.wrapping_add(self.size);
        start..end_exclusive
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegisterRangeTable {
    entries: Vec<RegisterRangeEntry>,
}

impl RegisterRangeTable {
    pub fn with_default_range() -> Self {
        Self {
            entries: vec![RegisterRangeEntry::default()],
        }
    }

    pub fn entries(&self) -> &[RegisterRangeEntry] {
        &self.entries
    }

    pub fn add_range(&mut self, entry: RegisterRangeEntry) {
        self.entries.push(entry);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn enabled_entries(&self) -> impl Iterator<Item = &RegisterRangeEntry> {
        self.entries.iter().filter(|entry| entry.enabled)
    }

    pub fn contains_address(&self, address: i32) -> bool {
        self.enabled_entries()
            .any(|entry| entry.contains_address(address))
    }

    /// Mirrors BModbusRegisterRangeTable.getValidAddressArray(): unique,
    /// sorted, zero-based addresses from enabled ranges.
    pub fn valid_address_array(&self) -> Vec<i32> {
        let mut addresses = BTreeSet::new();
        for entry in self.enabled_entries() {
            addresses.extend(entry.zero_based_addresses());
        }
        addresses.into_iter().collect()
    }
}

/// Niagara server-side device memory image. Register maps are byte-addressed
/// (two entries per 16-bit register); coil/status maps are bit-addressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerMemoryError {
    IllegalDataAddress { function_code: u8, address: u32, quantity: u16 },
    InvalidQuantity,
    AddressOverflow,
    FileRecordUnavailable { file_number: u16, start_record: u16, record_count: u16 },
    FileRecordLengthMismatch { expected: usize, actual: usize },
    PersistedDataLengthMismatch { expected: usize, actual: usize },
    InvalidPersistedFileRecord { index: usize },
    OverlappingPersistedFileRecords { first: usize, second: usize },
    MissingStringRecordImage { file_number: u16, start_record: u16 },
    StringRecordImageMismatch { file_number: u16, start_record: u16 },
}

impl ServerMemoryError {
    pub const fn modbus_exception_code(&self) -> u8 { 2 }
}

impl core::fmt::Display for ServerMemoryError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::IllegalDataAddress { function_code, address, quantity } =>
                write!(f, "illegal data address for FC{function_code}: {address}+{quantity}"),
            Self::InvalidQuantity => write!(f, "Modbus quantity must be nonzero"),
            Self::AddressOverflow => write!(f, "Modbus address range overflows"),
            Self::FileRecordUnavailable { file_number, start_record, record_count } =>
                write!(f, "file record range unavailable: file {file_number}, record {start_record}, count {record_count}"),
            Self::FileRecordLengthMismatch { expected, actual } =>
                write!(f, "file record data length mismatch: expected {expected}, got {actual}"),
            Self::PersistedDataLengthMismatch { expected, actual } =>
                write!(f, "persisted Modbus range data length mismatch: expected {expected}, got {actual}"),
            Self::InvalidPersistedFileRecord { index } =>
                write!(f, "invalid persisted Modbus file record at index {index}"),
            Self::OverlappingPersistedFileRecords { first, second } =>
                write!(f, "persisted Modbus file records {first} and {second} overlap"),
            Self::MissingStringRecordImage { file_number, start_record } =>
                write!(f, "persisted String Record has no file image: file {file_number}, record {start_record}"),
            Self::StringRecordImageMismatch { file_number, start_record } =>
                write!(f, "persisted String Record image mismatch: file {file_number}, record {start_record}"),
        }
    }
}
impl std::error::Error for ServerMemoryError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFileRecord {
    pub file_number: u16,
    pub start_record: u16,
    /// Raw Modbus record data; each record is exactly two bytes.
    pub bytes: Vec<u8>,
}

/// Station-owned equivalent of Niagara BModbusServerStringRecord.
///
/// The byte encoding is explicit: the Station host supplies bytes in the
/// configured Java-compatible charset. A padding pattern is repeated until
/// the fixed record capacity is filled, matching BModbusStringRecord.padBytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStringRecordState {
    pub file_number: u16,
    pub start_record: u16,
    pub record_length: u16,
    pub input: String,
    pub output: String,
    pub padding: Option<Vec<u8>>,
    pub write_on_input_change: bool,
    pub write_successful: bool,
    pub revision: u64,
    bytes: Vec<u8>,
}

impl ServerStringRecordState {
    pub fn new(
        file_number: u16,
        start_record: u16,
        record_length: u16,
        padding: Option<Vec<u8>>,
    ) -> Result<Self, ServerMemoryError> {
        if record_length == 0 || padding.as_ref().is_some_and(Vec::is_empty) {
            return Err(ServerMemoryError::FileRecordUnavailable {
                file_number, start_record, record_count: record_length,
            });
        }
        let bytes = Self::encode_fixed(&[], usize::from(record_length) * 2, padding.as_deref());
        Ok(Self {
            file_number, start_record, record_length, input: String::new(),
            output: String::new(), padding, write_on_input_change: false,
            write_successful: false, revision: 0, bytes,
        })
    }

    fn encode_fixed(input: &[u8], capacity: usize, padding: Option<&[u8]>) -> Vec<u8> {
        let mut bytes = vec![0; capacity];
        let copied = input.len().min(capacity);
        bytes[..copied].copy_from_slice(&input[..copied]);
        if copied < capacity {
            if let Some(pattern) = padding.filter(|pattern| !pattern.is_empty()) {
                for (index, slot) in bytes[copied..].iter_mut().enumerate() {
                    *slot = pattern[index % pattern.len()];
                }
            }
        }
        bytes
    }

    /// Mirrors the Niagara input subscriber: only an enabled
    /// writeOnInputChange property schedules a write action.
    pub fn set_input(&mut self, value: impl Into<String>, encoded_input: &[u8]) -> Option<Vec<u8>> {
        self.input = value.into();
        if !self.write_on_input_change { return None; }
        Some(Self::encode_fixed(
            encoded_input, usize::from(self.record_length) * 2, self.padding.as_deref(),
        ))
    }

    /// Complete the asynchronous Station write action. The successful event
    /// is raised only after the caller has received an admitted transport ACK.
    pub fn complete_write(&mut self, bytes: &[u8]) -> Result<(), ServerMemoryError> {
        let expected = usize::from(self.record_length) * 2;
        if bytes.len() != expected {
            return Err(ServerMemoryError::FileRecordLengthMismatch { expected, actual: bytes.len() });
        }
        self.bytes.copy_from_slice(bytes);
        self.output = String::from_utf8_lossy(bytes).trim().to_owned();
        self.write_successful = true;
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    /// Apply a remote FC21 update to the Station component image. The
    /// dispatcher still owns LEASE→ARB→VALID admission and atomic commit.
    pub fn apply_remote_bytes(&mut self, start: u16, bytes: &[u8]) -> Result<(), ServerMemoryError> {
        let expected = usize::from(self.record_length) * 2;
        if start != self.start_record || bytes.len() != expected {
            return Err(ServerMemoryError::FileRecordLengthMismatch { expected, actual: bytes.len() });
        }
        self.bytes.copy_from_slice(bytes);
        self.output = String::from_utf8_lossy(bytes).trim().to_owned();
        self.write_successful = false;
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    pub fn file_record(&self) -> ServerFileRecord {
        ServerFileRecord {
            file_number: self.file_number,
            start_record: self.start_record,
            bytes: self.bytes.clone(),
        }
    }

    pub fn output_bytes(&self) -> &[u8] { &self.bytes }
}

impl ServerFileRecord {
    /// Build the fixed-size data blob used by Niagara BModbusServerStringRecord.
    /// The record length is measured in 16-bit records; short source data is
    /// padded with zero bytes and long data is truncated to recordLength*2.
    pub fn from_string_record(
        file_number: u16, start_record: u16, record_length: u16, source: &[u8],
    ) -> Result<Self, ServerMemoryError> {
        if record_length == 0 {
            return Err(ServerMemoryError::FileRecordUnavailable {
                file_number, start_record, record_count: record_length,
            });
        }
        let bytes = crate::point_data::pad_string_bytes(source, usize::from(record_length), None);
        Ok(Self { file_number, start_record, bytes })
    }

    pub fn record_count(&self) -> usize { self.bytes.len() / 2 }
    pub fn contains(&self, start: u16, count: u16) -> bool {
        let begin = usize::from(start);
        let end = begin.saturating_add(usize::from(count));
        let own_begin = usize::from(self.start_record);
        let own_end = own_begin.saturating_add(self.record_count());
        count > 0 && begin >= own_begin && end <= own_end
    }
    pub fn read(&self, start: u16, count: u16) -> Option<Vec<u8>> {
        if !self.contains(start, count) { return None; }
        let offset = (usize::from(start) - usize::from(self.start_record)) * 2;
        Some(self.bytes[offset..offset + usize::from(count) * 2].to_vec())
    }
    pub fn write(&mut self, start: u16, count: u16, data: &[u8]) -> Result<Vec<u8>, ServerMemoryError> {
        let expected = usize::from(count) * 2;
        if data.len() != expected {
            return Err(ServerMemoryError::FileRecordLengthMismatch { expected, actual: data.len() });
        }
        if !self.contains(start, count) {
            return Err(ServerMemoryError::FileRecordUnavailable { file_number: self.file_number, start_record: start, record_count: count });
        }
        let offset = (usize::from(start) - usize::from(self.start_record)) * 2;
        self.bytes[offset..offset + expected].copy_from_slice(data);
        Ok(data.to_vec())
    }
}

trait PersistedByteValue {
    fn from_byte(value: u8) -> Self;
    fn as_byte(&self) -> u8;
}
impl PersistedByteValue for u8 {
    fn from_byte(value: u8) -> Self { value }
    fn as_byte(&self) -> u8 { *self }
}
impl PersistedByteValue for bool {
    fn from_byte(value: u8) -> Self { value != 0 }
    fn as_byte(&self) -> u8 { if *self { 0xff } else { 0 } }
}

/// Persisted byte images for Niagara server register ranges. Each vector
/// entry corresponds to the same-index range in its RegisterRangeTable.
/// Disabled ranges have no image; discrete inputs are intentionally omitted
/// because Niagara initializes its input-status map to false on start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerPersistedImage {
    pub coils: Vec<Option<Vec<u8>>>,
    pub holding_registers: Vec<Option<Vec<u8>>>,
    pub input_registers: Vec<Option<Vec<u8>>>,
    /// Niagara BModbusServerStringRecord BBlob payloads are Station component
    /// data, not part of the four register-map persistedData arrays.
    pub file_records: Vec<ServerFileRecord>,
    pub string_records: Vec<ServerStringRecordState>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerDeviceMemory {
    pub valid_holding_registers: RegisterRangeTable,
    pub valid_input_registers: RegisterRangeTable,
    pub valid_coils: RegisterRangeTable,
    pub valid_discrete_inputs: RegisterRangeTable,
    holding_register_bytes: BTreeMap<u32, u8>,
    input_register_bytes: BTreeMap<u32, u8>,
    coils: BTreeMap<u32, bool>,
    discrete_inputs: BTreeMap<u32, bool>,
    pub file_records: Vec<ServerFileRecord>,
    pub string_records: Vec<ServerStringRecordState>,
}

impl ServerDeviceMemory {
    pub fn from_ranges(
        holding: RegisterRangeTable,
        input: RegisterRangeTable,
        coils: RegisterRangeTable,
        discrete_inputs: RegisterRangeTable,
    ) -> Self {
        let mut memory = Self { valid_holding_registers: holding, valid_input_registers: input,
            valid_coils: coils, valid_discrete_inputs: discrete_inputs, ..Self::default() };
        for a in memory.valid_holding_registers.valid_address_array() { memory.holding_register_bytes.insert((a as u32)*2, 0); memory.holding_register_bytes.insert((a as u32)*2+1, 0); }
        for a in memory.valid_input_registers.valid_address_array() { memory.input_register_bytes.insert((a as u32)*2, 0); memory.input_register_bytes.insert((a as u32)*2+1, 0); }
        for a in memory.valid_coils.valid_address_array() { memory.coils.insert(a as u32, false); }
        for a in memory.valid_discrete_inputs.valid_address_array() { memory.discrete_inputs.insert(a as u32, false); }
        memory
    }

    /// Restore Niagara's hidden persistedData blobs after the four maps
    /// have been initialized from the configured address ranges.
    pub fn from_ranges_with_persisted(
        holding: RegisterRangeTable,
        input: RegisterRangeTable,
        coils: RegisterRangeTable,
        discrete_inputs: RegisterRangeTable,
        persisted: &ServerPersistedImage,
    ) -> Result<Self, ServerMemoryError> {
        let mut memory = Self::from_ranges(holding, input, coils, discrete_inputs);
        Self::restore_range_bytes(&memory.valid_coils, &mut memory.coils, &persisted.coils, false)?;
        Self::restore_range_bytes(&memory.valid_holding_registers, &mut memory.holding_register_bytes, &persisted.holding_registers, true)?;
        Self::restore_range_bytes(&memory.valid_input_registers, &mut memory.input_register_bytes, &persisted.input_registers, true)?;
        Self::validate_persisted_file_records(persisted)?;
        memory.file_records = persisted.file_records.clone();
        memory.string_records = persisted.string_records.clone();
        Ok(memory)
    }

    /// Validate the File Manager portion before restoring it into the live
    /// Station device. A corrupt snapshot must not publish overlapping ranges,
    /// truncated records, or String Record components detached from FC20/21 data.
    fn validate_persisted_file_records(
        persisted: &ServerPersistedImage,
    ) -> Result<(), ServerMemoryError> {
        for (index, record) in persisted.file_records.iter().enumerate() {
            if record.bytes.is_empty() || record.bytes.len() % 2 != 0
                || record.record_count() == 0
                || usize::from(record.start_record) + record.record_count() > usize::from(u16::MAX) + 1
            {
                return Err(ServerMemoryError::InvalidPersistedFileRecord { index });
            }
            for (other_index, other) in persisted.file_records.iter().enumerate().take(index) {
                if record.file_number != other.file_number { continue; }
                let start = usize::from(record.start_record);
                let end = start + record.record_count();
                let other_start = usize::from(other.start_record);
                let other_end = other_start + other.record_count();
                if start < other_end && other_start < end {
                    return Err(ServerMemoryError::OverlappingPersistedFileRecords {
                        first: other_index, second: index,
                    });
                }
            }
        }

        for component in &persisted.string_records {
            if component.record_length == 0
                || usize::from(component.start_record) + usize::from(component.record_length)
                    > usize::from(u16::MAX) + 1
            {
                return Err(ServerMemoryError::InvalidPersistedFileRecord {
                    index: persisted.file_records.len(),
                });
            }
            let Some(image) = persisted.file_records.iter().find(|record|
                record.file_number == component.file_number
                    && record.start_record == component.start_record
            ) else {
                return Err(ServerMemoryError::MissingStringRecordImage {
                    file_number: component.file_number, start_record: component.start_record,
                });
            };
            let expected = component.file_record();
            if image.record_count() != usize::from(component.record_length) || image != &expected {
                return Err(ServerMemoryError::StringRecordImageMismatch {
                    file_number: component.file_number, start_record: component.start_record,
                });
            }
        }
        Ok(())
    }

    fn restore_range_bytes<V: PersistedByteValue>(
        table: &RegisterRangeTable,
        target: &mut BTreeMap<u32, V>,
        persisted: &[Option<Vec<u8>>],
        register_data: bool,
    ) -> Result<(), ServerMemoryError> {
        for (index, range) in table.entries().iter().enumerate() {
            if !range.enabled { continue; }
            let Some(bytes) = persisted.get(index).and_then(Option::as_ref) else { continue };
            let expected = (range.size.max(0) as usize) * if register_data { 2 } else { 1 };
            if bytes.len() != expected {
                return Err(ServerMemoryError::PersistedDataLengthMismatch { expected, actual: bytes.len() });
            }
            let mut address = range.starting_address_offset.wrapping_sub(1) as u32;
            if register_data {
                for pair in bytes.as_chunks::<2>().0 {
                    target.insert(address * 2, V::from_byte(pair[0]));
                    target.insert(address * 2 + 1, V::from_byte(pair[1]));
                    address = address.wrapping_add(1);
                }
            } else {
                for byte in bytes {
                    target.insert(address, V::from_byte(*byte));
                    address = address.wrapping_add(1);
                }
            }
        }
        Ok(())
    }

    /// Snapshot the exact byte arrays Niagara writes back to each range's
    /// hidden persistedData property. The Station store owns durable storage.
    pub fn persisted_snapshot(&self) -> ServerPersistedImage {
        ServerPersistedImage {
            coils: Self::snapshot_range_bytes(&self.valid_coils, &self.coils, false),
            holding_registers: Self::snapshot_range_bytes(&self.valid_holding_registers, &self.holding_register_bytes, true),
            input_registers: Self::snapshot_range_bytes(&self.valid_input_registers, &self.input_register_bytes, true),
            file_records: self.file_records.clone(),
            string_records: self.string_records.clone(),
        }
    }

    fn snapshot_range_bytes<V: PersistedByteValue>(
        table: &RegisterRangeTable,
        source: &BTreeMap<u32, V>,
        register_data: bool,
    ) -> Vec<Option<Vec<u8>>> {
        table.entries().iter().map(|range| {
            if !range.enabled { return None; }
            let mut bytes = Vec::with_capacity(range.size.max(0) as usize * if register_data { 2 } else { 1 });
            let mut address = range.starting_address_offset.wrapping_sub(1) as u32;
            for _ in 0..range.size.max(0) {
                if register_data {
                    bytes.push(source.get(&(address * 2)).map_or(0, |value| value.as_byte()));
                    bytes.push(source.get(&(address * 2 + 1)).map_or(0, |value| value.as_byte()));
                } else {
                    bytes.push(source.get(&address).map_or(0, |value| value.as_byte()));
                }
                address = address.wrapping_add(1);
            }
            Some(bytes)
        }).collect()
    }

    fn range_end(address: u32, quantity: u16) -> Result<u32, ServerMemoryError> {
        if quantity == 0 { return Err(ServerMemoryError::InvalidQuantity); }
        address.checked_add(u32::from(quantity)).ok_or(ServerMemoryError::AddressOverflow)
    }

    fn check_register_map(map: &BTreeMap<u32, u8>, address: u32, quantity: u16, fc: u8) -> Result<(), ServerMemoryError> {
        let end = Self::range_end(address, quantity)?;
        let start_byte = address.checked_mul(2).ok_or(ServerMemoryError::AddressOverflow)?;
        let end_byte = end.checked_mul(2).ok_or(ServerMemoryError::AddressOverflow)?;
        if (start_byte..end_byte).any(|i| !map.contains_key(&i)) {
            return Err(ServerMemoryError::IllegalDataAddress { function_code: fc, address, quantity });
        }
        Ok(())
    }

    fn read_register_map(map: &BTreeMap<u32, u8>, address: u32, quantity: u16, fc: u8) -> Result<Vec<u8>, ServerMemoryError> {
        Self::check_register_map(map, address, quantity, fc)?;
        let start = address * 2;
        Ok((start..start + u32::from(quantity) * 2).map(|i| map[&i]).collect())
    }

    fn write_register_map(map: &mut BTreeMap<u32, u8>, address: u32, data: &[u8], fc: u8) -> Result<(), ServerMemoryError> {
        if data.is_empty() || data.len() % 2 != 0 { return Err(ServerMemoryError::InvalidQuantity); }
        let quantity = u16::try_from(data.len() / 2).map_err(|_| ServerMemoryError::InvalidQuantity)?;
        Self::check_register_map(map, address, quantity, fc)?;
        let start = address * 2;
        for (offset, byte) in data.iter().enumerate() { map.insert(start + offset as u32, *byte); }
        Ok(())
    }

    pub fn read_holding_registers(&self, address: u32, quantity: u16) -> Result<Vec<u8>, ServerMemoryError> {
        Self::read_register_map(&self.holding_register_bytes, address, quantity, 3)
    }
    pub fn write_holding_registers(&mut self, address: u32, data: &[u8]) -> Result<(), ServerMemoryError> {
        Self::write_register_map(&mut self.holding_register_bytes, address, data, 16)
    }
    pub fn read_input_registers(&self, address: u32, quantity: u16) -> Result<Vec<u8>, ServerMemoryError> {
        Self::read_register_map(&self.input_register_bytes, address, quantity, 4)
    }
    pub fn write_input_registers(&mut self, address: u32, data: &[u8]) -> Result<(), ServerMemoryError> {
        Self::write_register_map(&mut self.input_register_bytes, address, data, 4)
    }

    fn read_bits(map: &BTreeMap<u32, bool>, address: u32, quantity: u16, fc: u8) -> Result<Vec<u8>, ServerMemoryError> {
        let end = Self::range_end(address, quantity)?;
        if (address..end).any(|i| !map.contains_key(&i)) {
            return Err(ServerMemoryError::IllegalDataAddress { function_code: fc, address, quantity });
        }
        let mut bytes = vec![0u8; usize::from(quantity).div_ceil(8)];
        for bit in 0..u32::from(quantity) {
            if map[&(address + bit)] { bytes[(bit / 8) as usize] |= 1 << (bit % 8); }
        }
        Ok(bytes)
    }
    pub fn read_coils(&self, address: u32, quantity: u16) -> Result<Vec<u8>, ServerMemoryError> {
        Self::read_bits(&self.coils, address, quantity, 1)
    }
    pub fn read_discrete_inputs(&self, address: u32, quantity: u16) -> Result<Vec<u8>, ServerMemoryError> {
        Self::read_bits(&self.discrete_inputs, address, quantity, 2)
    }
    pub fn write_single_coil(&mut self, address: u32, value: bool) -> Result<(), ServerMemoryError> {
        let Some(slot) = self.coils.get_mut(&address) else {
            return Err(ServerMemoryError::IllegalDataAddress { function_code: 5, address, quantity: 1 });
        };
        *slot = value;
        Ok(())
    }
    pub fn write_multiple_coils(&mut self, address: u32, quantity: u16, packed: &[u8]) -> Result<(), ServerMemoryError> {
        let expected = usize::from(quantity).div_ceil(8);
        if quantity == 0 || packed.len() != expected {
            return Err(ServerMemoryError::FileRecordLengthMismatch { expected, actual: packed.len() });
        }
        let end = Self::range_end(address, quantity)?;
        if (address..end).any(|i| !self.coils.contains_key(&i)) {
            return Err(ServerMemoryError::IllegalDataAddress { function_code: 15, address, quantity });
        }
        for bit in 0..u32::from(quantity) {
            self.coils.insert(address + bit, packed[(bit / 8) as usize] & (1 << (bit % 8)) != 0);
        }
        Ok(())
    }
    pub fn write_discrete_input(&mut self, address: u32, value: bool) -> Result<(), ServerMemoryError> {
        let Some(slot) = self.discrete_inputs.get_mut(&address) else {
            return Err(ServerMemoryError::IllegalDataAddress { function_code: 2, address, quantity: 1 });
        };
        *slot = value;
        Ok(())
    }
    /// Register a Niagara server string component and its File Record image
    /// together so FC20/FC21 and Station properties share one byte image.
    pub fn add_string_record(&mut self, record: ServerStringRecordState) -> Result<(), ServerMemoryError> {
        if self.file_records.iter().any(|existing| existing.file_number == record.file_number
            && existing.start_record == record.start_record) {
            return Err(ServerMemoryError::FileRecordUnavailable {
                file_number: record.file_number, start_record: record.start_record,
                record_count: record.record_length,
            });
        }
        self.file_records.push(record.file_record());
        self.string_records.push(record);
        Ok(())
    }

    /// Update the Station input property and return the Niagara write-action
    /// payload when writeOnInputChange is enabled. No transport is performed
    /// here; the Station scheduler submits the returned bytes through its
    /// normal command/admission path.
    pub fn set_string_record_input(
        &mut self,
        file: u16,
        start: u16,
        value: impl Into<String>,
        encoded_input: &[u8],
    ) -> Result<Option<Vec<u8>>, ServerMemoryError> {
        let Some(component) = self.string_records.iter_mut()
            .find(|record| record.file_number == file && record.start_record == start) else {
            return Err(ServerMemoryError::FileRecordUnavailable {
                file_number: file, start_record: start, record_count: 1,
            });
        };
        Ok(component.set_input(value, encoded_input))
    }

    /// Commit the asynchronous write action only after the transport reports
    /// success, keeping the Station component and FC20/FC21 backing image in
    /// lockstep.
    pub fn complete_string_record_write(
        &mut self,
        file: u16,
        start: u16,
        bytes: &[u8],
    ) -> Result<(), ServerMemoryError> {
        let Some(index) = self.string_records.iter()
            .position(|record| record.file_number == file && record.start_record == start) else {
            return Err(ServerMemoryError::FileRecordUnavailable {
                file_number: file, start_record: start, record_count: 1,
            });
        };
        self.string_records[index].complete_write(bytes)?;
        let image = self.string_records[index].file_record();
        if let Some(existing) = self.file_records.iter_mut()
            .find(|record| record.file_number == file && record.start_record == start) {
            *existing = image;
        } else {
            self.file_records.push(image);
        }
        Ok(())
    }

    pub fn read_file_records(&self, file: u16, start: u16, count: u16) -> Result<Vec<u8>, ServerMemoryError> {
        self.file_records.iter().find(|r| r.file_number == file && r.contains(start, count))
            .and_then(|r| r.read(start, count))
            .ok_or(ServerMemoryError::FileRecordUnavailable { file_number: file, start_record: start, record_count: count })
    }

    pub fn write_file_records(&mut self, file: u16, start: u16, count: u16, data: &[u8]) -> Result<Vec<u8>, ServerMemoryError> {
        let Some(record) = self.file_records.iter_mut().find(|r| r.file_number == file && r.contains(start, count)) else {
            return Err(ServerMemoryError::FileRecordUnavailable { file_number: file, start_record: start, record_count: count });
        };
        let echoed = record.write(start, count, data)?;
        if let Some(component) = self.string_records.iter_mut().find(|r| r.file_number == file
            && start >= r.start_record
            && usize::from(start - r.start_record) + usize::from(count) <= usize::from(r.record_length)) {
            let offset = usize::from(start - component.start_record) * 2;
            let end = offset + data.len();
            component.bytes[offset..end].copy_from_slice(data);
            component.output = String::from_utf8_lossy(&component.bytes).trim().to_owned();
            component.write_successful = false;
            component.revision = component.revision.wrapping_add(1);
        }
        Ok(echoed)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_file_manager_image_restores_only_when_ranges_and_components_match() {
        let mut memory = ServerDeviceMemory::default();
        let mut ranges = RegisterRangeTable::default();
        ranges.add_range(RegisterRangeEntry { starting_address_offset: 1, size: 2, ..RegisterRangeEntry::default() });
        let descriptor = crate::file_manager::StationFileManager::create_string_record(
            &mut memory, 7, 10, 2, Some(vec![0xee]), true,
        ).unwrap();
        assert_eq!(descriptor.start_record, 10);
        let snapshot = memory.persisted_snapshot();
        let restored = ServerDeviceMemory::from_ranges_with_persisted(
            ranges.clone(), RegisterRangeTable::default(), RegisterRangeTable::default(),
            RegisterRangeTable::default(), &snapshot,
        ).unwrap();
        assert_eq!(restored.file_records, memory.file_records);
        assert_eq!(restored.string_records, memory.string_records);
    }

    #[test]
    fn persisted_file_manager_rejects_odd_or_empty_record_payloads() {
        let mut snapshot = ServerPersistedImage::default();
        snapshot.file_records.push(ServerFileRecord {
            file_number: 1, start_record: 0, bytes: vec![1, 2, 3],
        });
        let result = ServerDeviceMemory::from_ranges_with_persisted(
            RegisterRangeTable::default(), RegisterRangeTable::default(),
            RegisterRangeTable::default(), RegisterRangeTable::default(), &snapshot,
        );
        assert!(matches!(result, Err(ServerMemoryError::InvalidPersistedFileRecord { index: 0 })));
    }

    #[test]
    fn persisted_file_manager_rejects_overlapping_ranges_for_same_file() {
        let mut snapshot = ServerPersistedImage::default();
        snapshot.file_records.extend([
            ServerFileRecord { file_number: 1, start_record: 4, bytes: vec![0; 8] },
            ServerFileRecord { file_number: 1, start_record: 7, bytes: vec![0; 4] },
        ]);
        let result = ServerDeviceMemory::from_ranges_with_persisted(
            RegisterRangeTable::default(), RegisterRangeTable::default(),
            RegisterRangeTable::default(), RegisterRangeTable::default(), &snapshot,
        );
        assert!(matches!(result, Err(ServerMemoryError::OverlappingPersistedFileRecords { first: 0, second: 1 })));
    }

    #[test]
    fn persisted_string_record_requires_matching_file_record_image() {
        let mut memory = ServerDeviceMemory::default();
        crate::file_manager::StationFileManager::create_string_record(
            &mut memory, 2, 8, 2, None, false,
        ).unwrap();
        let mut snapshot = memory.persisted_snapshot();
        snapshot.file_records.clear();
        let result = ServerDeviceMemory::from_ranges_with_persisted(
            RegisterRangeTable::default(), RegisterRangeTable::default(),
            RegisterRangeTable::default(), RegisterRangeTable::default(), &snapshot,
        );
        assert!(matches!(result, Err(ServerMemoryError::MissingStringRecordImage { file_number: 2, start_record: 8 })));
    }

    #[test]
    fn persisted_file_record_cannot_wrap_past_last_record_address() {
        let mut snapshot = ServerPersistedImage::default();
        snapshot.file_records.push(ServerFileRecord {
            file_number: 1, start_record: u16::MAX, bytes: vec![0; 4],
        });
        let result = ServerDeviceMemory::from_ranges_with_persisted(
            RegisterRangeTable::default(), RegisterRangeTable::default(),
            RegisterRangeTable::default(), RegisterRangeTable::default(), &snapshot,
        );
        assert!(matches!(result, Err(ServerMemoryError::InvalidPersistedFileRecord { index: 0 })));
    }

    #[test]
    fn persisted_string_record_rejects_stale_file_image_bytes() {
        let mut memory = ServerDeviceMemory::default();
        crate::file_manager::StationFileManager::create_string_record(
            &mut memory, 2, 8, 2, None, false,
        ).unwrap();
        let mut snapshot = memory.persisted_snapshot();
        snapshot.file_records[0].bytes[0] = 0xff;
        let result = ServerDeviceMemory::from_ranges_with_persisted(
            RegisterRangeTable::default(), RegisterRangeTable::default(),
            RegisterRangeTable::default(), RegisterRangeTable::default(), &snapshot,
        );
        assert!(matches!(result, Err(ServerMemoryError::StringRecordImageMismatch { file_number: 2, start_record: 8 })));
    }

    #[test]
    fn range_defaults_match_niagara() {
        assert_eq!(
            RegisterRangeEntry::default(),
            RegisterRangeEntry {
                enabled: true,
                critical_data: false,
                starting_address_offset: 1,
                size: 64,
            }
        );
    }

    #[test]
    fn contains_address_uses_inclusive_end_and_enabled_flag() {
        let range = RegisterRangeEntry {
            starting_address_offset: 100,
            size: 4,
            ..RegisterRangeEntry::default()
        };
        assert!(range.contains_address(100));
        assert!(range.contains_address(103));
        assert!(!range.contains_address(104));
        let disabled = RegisterRangeEntry { enabled: false, ..range };
        assert!(!disabled.contains_address(100));
    }

    #[test]
    fn valid_addresses_are_zero_based_unique_and_sorted() {
        let mut table = RegisterRangeTable::default();
        table.add_range(RegisterRangeEntry {
            starting_address_offset: 1,
            size: 4,
            ..RegisterRangeEntry::default()
        });
        table.add_range(RegisterRangeEntry {
            starting_address_offset: 3,
            size: 3,
            ..RegisterRangeEntry::default()
        });
        assert_eq!(table.valid_address_array(), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn persistence_encodes_boolean_bytes_and_critical_word_bytes() {
        let range = RegisterRangeEntry {
            starting_address_offset: 2,
            size: 3,
            ..RegisterRangeEntry::default()
        };
        let mut bits = BTreeMap::new();
        bits.insert(1, 1);
        bits.insert(2, 0);
        assert_eq!(range.encode_persisted_data(&bits, false).unwrap(), [0xff, 0, 0]);

        let critical = RegisterRangeEntry {
            starting_address_offset: 2,
            size: 2,
            ..RegisterRangeEntry::default()
        };
        let words = BTreeMap::from([(2, 0xaa), (3, 0x55), (4, 0x12), (5, 0x34)]);
        assert_eq!(
            critical.encode_persisted_data(&words, true).unwrap(),
            [0xaa, 0x55, 0x12, 0x34]
        );
    }

    #[test]
    fn register_persistence_fails_on_missing_byte_like_niagara() {
        let range = RegisterRangeEntry {
            starting_address_offset: 1,
            size: 1,
            ..RegisterRangeEntry::default()
        };
        assert_eq!(
            range.encode_persisted_data(&BTreeMap::new(), true),
            Err(PersistedDataError::MissingRegisterByte(0))
        );
    }

    #[test]
    fn disabled_ranges_are_not_exported() {
        let mut table = RegisterRangeTable::default();
        table.add_range(RegisterRangeEntry {
            enabled: false,
            starting_address_offset: 10,
            size: 2,
            ..RegisterRangeEntry::default()
        });
        assert!(!table.contains_address(10));
        assert!(table.valid_address_array().is_empty());
    }
}

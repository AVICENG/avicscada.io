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

#[cfg(test)]
mod tests {
    use super::*;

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


/// Niagara server-side device memory image. Register maps are byte-addressed
/// (two entries per 16-bit register); coil/status maps are bit-addressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerMemoryError {
    IllegalDataAddress { function_code: u8, address: u32, quantity: u16 },
    InvalidQuantity,
    AddressOverflow,
    FileRecordUnavailable { file_number: u16, start_record: u16, record_count: u16 },
    FileRecordOverlap { file_number: u16, record: u16 },
    FileRecordLengthMismatch { expected: usize, actual: usize },
    PersistedDataLengthMismatch { expected: usize, actual: usize },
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
            Self::FileRecordOverlap { file_number, record } =>
                write!(f, "file {file_number} has overlapping record {record}"),
            Self::FileRecordLengthMismatch { expected, actual } =>
                write!(f, "file record data length mismatch: expected {expected}, got {actual}"),
            Self::PersistedDataLengthMismatch { expected, actual } =>
                write!(f, "persisted Modbus range data length mismatch: expected {expected}, got {actual}"),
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

impl ServerFileRecord {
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
        Ok(memory)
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
                for pair in bytes.chunks_exact(2) {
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
        let mut bytes = vec![0u8; (usize::from(quantity) + 7) / 8];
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
        let expected = (usize::from(quantity) + 7) / 8;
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
    pub fn read_file_records(&self, file: u16, start: u16, count: u16) -> Result<Vec<u8>, ServerMemoryError> {
        let expected = usize::from(count) * 2;
        if count == 0 {
            return Err(ServerMemoryError::FileRecordUnavailable { file_number: file, start_record: start, record_count: count });
        }
        let request_start = u32::from(start);
        let request_end = request_start + u32::from(count);
        let mut output = vec![0u8; expected];
        let mut covered = vec![false; usize::from(count)];
        for record in self.file_records.iter().filter(|record| record.file_number == file) {
            let record_start = u32::from(record.start_record);
            let record_end = record_start + record.record_count() as u32;
            let overlap_start = request_start.max(record_start);
            let overlap_end = request_end.min(record_end);
            if overlap_start >= overlap_end { continue; }
            for record_number in overlap_start..overlap_end {
                let request_index = (record_number - request_start) as usize;
                if covered[request_index] {
                    return Err(ServerMemoryError::FileRecordOverlap { file_number: file, record: record_number as u16 });
                }
                let source_index = (record_number - record_start) as usize * 2;
                let target_index = request_index * 2;
                output[target_index..target_index + 2].copy_from_slice(&record.bytes[source_index..source_index + 2]);
                covered[request_index] = true;
            }
        }
        if covered.iter().any(|present| !present) {
            return Err(ServerMemoryError::FileRecordUnavailable { file_number: file, start_record: start, record_count: count });
        }
        Ok(output)
    }

    pub fn write_file_records(&mut self, file: u16, start: u16, count: u16, data: &[u8]) -> Result<Vec<u8>, ServerMemoryError> {
        let expected = usize::from(count) * 2;
        if data.len() != expected {
            return Err(ServerMemoryError::FileRecordLengthMismatch { expected, actual: data.len() });
        }
        if count == 0 {
            return Err(ServerMemoryError::FileRecordUnavailable { file_number: file, start_record: start, record_count: count });
        }
        let request_start = u32::from(start);
        let request_end = request_start + u32::from(count);
        let mut covered = vec![false; usize::from(count)];
        let mut writes: Vec<(usize, u16, u16, usize)> = Vec::new();
        for (record_index, record) in self.file_records.iter().enumerate().filter(|(_, record)| record.file_number == file) {
            let record_start = u32::from(record.start_record);
            let record_end = record_start + record.record_count() as u32;
            let overlap_start = request_start.max(record_start);
            let overlap_end = request_end.min(record_end);
            if overlap_start >= overlap_end { continue; }
            for record_number in overlap_start..overlap_end {
                let request_index = (record_number - request_start) as usize;
                if covered[request_index] {
                    return Err(ServerMemoryError::FileRecordOverlap { file_number: file, record: record_number as u16 });
                }
                covered[request_index] = true;
            }
            let overlap_count = (overlap_end - overlap_start) as u16;
            let data_offset = (overlap_start - request_start) as usize * 2;
            writes.push((record_index, overlap_start as u16, overlap_count, data_offset));
        }
        if covered.iter().any(|present| !present) {
            return Err(ServerMemoryError::FileRecordUnavailable { file_number: file, start_record: start, record_count: count });
        }
        for (record_index, record_start, record_count, data_offset) in writes {
            let byte_count = usize::from(record_count) * 2;
            self.file_records[record_index].write(
                record_start, record_count, &data[data_offset..data_offset + byte_count],
            )?;
        }
        Ok(data.to_vec())
    }
}

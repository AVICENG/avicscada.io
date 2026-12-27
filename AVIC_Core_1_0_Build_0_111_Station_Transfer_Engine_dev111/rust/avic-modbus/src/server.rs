//! Niagara Modbus server register-range contracts.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistedDataError {
    MissingCriticalByte(i32),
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
    /// Non-critical values are Boolean-like (nonzero => 0xff, zero/missing => 0).
    /// Critical values are stored as two raw bytes at keys index*2 and index*2+1.
    pub fn encode_persisted_data(
        &self,
        values: &BTreeMap<i32, u8>,
        critical_data: bool,
    ) -> Result<Vec<u8>, PersistedDataError> {
        let start = self.starting_address_offset.wrapping_sub(1);
        let mut bytes = Vec::with_capacity(
            self.size.max(0) as usize * if critical_data { 2 } else { 1 },
        );
        for index in 0..self.size.max(0) {
            let register_index = start.wrapping_add(index);
            if critical_data {
                let key = register_index.wrapping_mul(2);
                let high = values
                    .get(&key)
                    .copied()
                    .ok_or(PersistedDataError::MissingCriticalByte(key))?;
                let low_key = key.wrapping_add(1);
                let low = values
                    .get(&low_key)
                    .copied()
                    .ok_or(PersistedDataError::MissingCriticalByte(low_key))?;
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
    fn critical_persistence_fails_on_missing_byte_like_niagara() {
        let range = RegisterRangeEntry {
            starting_address_offset: 1,
            size: 1,
            ..RegisterRangeEntry::default()
        };
        assert_eq!(
            range.encode_persisted_data(&BTreeMap::new(), true),
            Err(PersistedDataError::MissingCriticalByte(0))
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

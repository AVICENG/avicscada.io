//! Niagara Modbus server register-range contracts.

use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterRangeEntry {
    pub enabled: bool,
    pub critical_data: bool,
    pub starting_address_offset: u32,
    pub size: u32,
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
    pub fn contains_address(&self, address: u32) -> bool {
        if !self.enabled || self.size == 0 {
            return false;
        }
        let end_inclusive = self
            .starting_address_offset
            .wrapping_add(self.size)
            .wrapping_sub(1);
        address >= self.starting_address_offset && address <= end_inclusive
    }

    /// Niagara maps the configured 1-based offset range to zero-based register
    /// image indexes: offset-1 through offset+size-2.
    pub fn zero_based_addresses(&self) -> impl Iterator<Item = u32> + '_ {
        let start = self.starting_address_offset.saturating_sub(1);
        let end_exclusive = start.saturating_add(self.size);
        start..end_exclusive
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegisterRangeTable {
    entries: Vec<RegisterRangeEntry>,
}

impl RegisterRangeTable {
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

    pub fn contains_address(&self, address: u32) -> bool {
        self.enabled_entries()
            .any(|entry| entry.contains_address(address))
    }

    /// Mirrors BModbusRegisterRangeTable.getValidAddressArray(): unique,
    /// sorted, zero-based addresses from enabled ranges.
    pub fn valid_address_array(&self) -> Vec<u32> {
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

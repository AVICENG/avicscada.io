//! Niagara client poll configuration contracts.

use crate::{AddressFormat, FlexAddress, RegisterKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommStatusDescription {
    Ok,
    IllegalFunction,
    IllegalDataAddress,
    IllegalDataValue,
    SlaveDeviceFailure,
    Acknowledge,
    SlaveDeviceBusy,
    NegativeAcknowledge,
    MemoryParityError,
    DeviceTimeout,
    GatewayPathUnavailable,
    GatewayTargetDeviceFailedToRespond,
    CrcError,
    LrcError,
    OtherError,
    OkNotActive,
    Down,
    Fault,
    Disabled,
    Unknown,
}

impl CommStatusDescription {
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::IllegalFunction => "illegalFunction",
            Self::IllegalDataAddress => "illegalDataAddress",
            Self::IllegalDataValue => "illegalDataValue",
            Self::SlaveDeviceFailure => "slaveDeviceFailure",
            Self::Acknowledge => "acknowledge",
            Self::SlaveDeviceBusy => "slaveDeviceBusy",
            Self::NegativeAcknowledge => "negativeAcknowledge",
            Self::MemoryParityError => "memoryParityError",
            Self::DeviceTimeout => "deviceTimeout",
            Self::GatewayPathUnavailable => "gatewayPathUnavailable",
            Self::GatewayTargetDeviceFailedToRespond => "gatewayTargetDeviceFailedToRespond",
            Self::CrcError => "crcError",
            Self::LrcError => "lrcError",
            Self::OtherError => "otherError",
            Self::OkNotActive => "okNotActive",
            Self::Down => "down",
            Self::Fault => "fault",
            Self::Disabled => "disabled",
            Self::Unknown => "unknown",
        }
    }

    pub const fn from_error_code(code: i32) -> Self {
        match code {
            0 => Self::Ok,
            1 => Self::IllegalFunction,
            2 => Self::IllegalDataAddress,
            3 => Self::IllegalDataValue,
            4 => Self::SlaveDeviceFailure,
            5 => Self::Acknowledge,
            6 => Self::SlaveDeviceBusy,
            7 => Self::NegativeAcknowledge,
            8 => Self::MemoryParityError,
            9 => Self::DeviceTimeout,
            10 => Self::GatewayPathUnavailable,
            11 => Self::GatewayTargetDeviceFailedToRespond,
            -1 => Self::CrcError,
            -2 => Self::OkNotActive,
            -3 => Self::Unknown,
            -4 => Self::OtherError,
            -5 => Self::LrcError,
            -6 => Self::Down,
            -7 => Self::Fault,
            -8 => Self::Disabled,
            _ => Self::OtherError,
        }
    }
}

/// Niagara BCommStatus's errorCode + errorDescription pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CommStatus {
    pub error_code: i32,
    pub description: CommStatusDescription,
}

impl Default for CommStatus {
    fn default() -> Self {
        Self::from_error_code(0)
    }
}

impl CommStatus {
    pub const fn from_error_code(error_code: i32) -> Self {
        Self {
            error_code,
            description: CommStatusDescription::from_error_code(error_code),
        }
    }

    /// Mirrors BCommStatus.toString(): negative statuses render only the tag.
    pub fn display_value(self) -> String {
        if self.error_code < 0 {
            self.description.tag().to_owned()
        } else {
            format!("{}:{}", self.error_code, self.description.tag())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollConfigError {
    ConsecutivePointsOutOfRange(u16),
    ReadGroupSizeOutOfRange(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollConfigEntry {
    pub enabled: bool,
    pub start_address: FlexAddress,
    pub register_kind: RegisterKind,
    pub consecutive_points_to_poll: u16,
    pub read_group_size: u8,
    pub read_status: CommStatus,
    /// Niagara keeps this as a private runtime cache, not a station property.
    pub byte_array: Option<Vec<u8>>,
}

impl Default for PollConfigEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            start_address: FlexAddress::default(),
            register_kind: RegisterKind::HoldingRegister,
            consecutive_points_to_poll: 0,
            read_group_size: 1,
            read_status: CommStatus::from_error_code(-2),
            byte_array: None,
        }
    }
}

impl PollConfigEntry {
    pub fn new(
        enabled: bool,
        register_kind: RegisterKind,
        start_address: FlexAddress,
        consecutive_points_to_poll: u16,
        read_group_size: u8,
    ) -> Result<Self, PollConfigError> {
        if consecutive_points_to_poll > 9_999 {
            return Err(PollConfigError::ConsecutivePointsOutOfRange(
                consecutive_points_to_poll,
            ));
        }
        if !(1..=2).contains(&read_group_size) {
            return Err(PollConfigError::ReadGroupSizeOutOfRange(read_group_size));
        }
        Ok(Self {
            enabled,
            register_kind,
            start_address,
            consecutive_points_to_poll,
            read_group_size,
            ..Self::default()
        })
    }

    /// Mirrors BDevicePollConfigEntry.validateAddress().
    pub fn validate_address(&mut self) {
        if self.start_address.format() != AddressFormat::Modbus {
            return;
        }
        if self.start_address.is_modbus_holding_address() {
            self.register_kind = RegisterKind::HoldingRegister;
        } else if self.start_address.is_modbus_input_address() {
            self.register_kind = RegisterKind::InputRegister;
        } else if self.start_address.is_modbus_coil_address() {
            self.register_kind = RegisterKind::DiscreteCoil;
        } else if self.start_address.is_modbus_status_address() {
            self.register_kind = RegisterKind::DiscreteInput;
        }
    }

    pub fn end_address_inclusive(&self) -> Option<i32> {
        let start = self.start_address.data_address().ok()?;
        let count = i32::from(self.consecutive_points_to_poll);
        start.checked_add(count)?.checked_sub(1)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollConfigTable {
    entries: Vec<PollConfigEntry>,
}

impl PollConfigTable {
    pub fn entries(&self) -> &[PollConfigEntry] {
        &self.entries
    }

    pub fn add_entry(&mut self, entry: PollConfigEntry) {
        self.entries.push(entry);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Mirrors the table's active/possible entry selectors: enabled + register kind.
    pub fn active_entries(&self, register_kind: RegisterKind) -> Vec<&PollConfigEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.enabled && entry.register_kind == register_kind)
            .collect()
    }

    /// Mirrors findPollConfigEntry(): the requested [start, start+count-1]
    /// must be fully contained by a configured poll interval.
    pub fn find_covering_entry(
        entries: &[PollConfigEntry],
        start_address: i32,
        number_of_points: u16,
    ) -> Option<&PollConfigEntry> {
        let requested_end = start_address
            .checked_add(i32::from(number_of_points))?
            .checked_sub(1)?;
        entries.iter().find(|entry| {
            let Ok(entry_start) = entry.start_address.data_address() else {
                return false;
            };
            let Some(entry_end) = entry.end_address_inclusive() else {
                return false;
            };
            start_address >= entry_start && requested_end <= entry_end
        })
    }

    /// Mirrors doLearnOptimumDevicePollConfig(): replaceExisting clears first;
    /// otherwise computed optimum entries are appended without deduplication.
    pub fn learn_optimum_device_poll_config(
        &mut self,
        optimum_entries: impl IntoIterator<Item = PollConfigEntry>,
        replace_existing: bool,
    ) {
        if replace_existing {
            self.clear();
        }
        self.entries.extend(optimum_entries);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niagara_poll_entry_defaults_are_preserved() {
        let entry = PollConfigEntry::default();
        assert!(entry.enabled);
        assert_eq!(entry.start_address, FlexAddress::new(AddressFormat::Hex, "0"));
        assert_eq!(entry.register_kind, RegisterKind::HoldingRegister);
        assert_eq!(entry.consecutive_points_to_poll, 0);
        assert_eq!(entry.read_group_size, 1);
        assert_eq!(entry.read_status, CommStatus::from_error_code(-2));
    }

    #[test]
    fn address_validation_selects_the_four_specific_register_bands() {
        let cases = [
            ("40001", RegisterKind::HoldingRegister),
            ("30001", RegisterKind::InputRegister),
            ("00001", RegisterKind::DiscreteCoil),
            ("10001", RegisterKind::DiscreteInput),
        ];
        for (address, expected) in cases {
            let mut entry = PollConfigEntry::default();
            entry.start_address = FlexAddress::new(AddressFormat::Modbus, address);
            entry.validate_address();
            assert_eq!(entry.register_kind, expected);
        }
    }

    #[test]
    fn address_validation_leaves_unclassified_2x_band_unchanged() {
        let mut entry = PollConfigEntry::default();
        entry.start_address = FlexAddress::new(AddressFormat::Modbus, "25000");
        entry.validate_address();
        assert_eq!(entry.register_kind, RegisterKind::HoldingRegister);
    }

    #[test]
    fn poll_table_requires_full_range_containment() {
        let entry = PollConfigEntry::new(
            true,
            RegisterKind::HoldingRegister,
            FlexAddress::new(AddressFormat::Modbus, "40001"),
            8,
            1,
        )
        .unwrap();
        assert!(PollConfigTable::find_covering_entry(&[entry.clone()], 2, 6).is_some());
        assert!(PollConfigTable::find_covering_entry(&[entry], 2, 7).is_none());
    }

    #[test]
    fn learn_optimum_replaces_or_appends_without_implicit_deduplication() {
        let entry = PollConfigEntry::default();
        let mut table = PollConfigTable::default();
        table.add_entry(entry.clone());
        table.learn_optimum_device_poll_config([entry.clone()], false);
        assert_eq!(table.entries().len(), 2);
        table.learn_optimum_device_poll_config([entry], true);
        assert_eq!(table.entries().len(), 1);
    }

    #[test]
    fn comm_status_codes_match_niagara_negative_statuses() {
        assert_eq!(CommStatus::from_error_code(-2).display_value(), "okNotActive");
        assert_eq!(CommStatus::from_error_code(-6).display_value(), "down");
        assert_eq!(CommStatus::from_error_code(2).display_value(), "2:illegalDataAddress");
    }
}

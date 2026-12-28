//! Niagara client poll configuration contracts.

use crate::{AddressFormat, DataByteOrder, DataType, FlexAddress, RegisterKind};

/// Niagara BModbusProxyExt$1 BasicContext marker.
pub const MODBUS_NO_ADDRESS_CHECK_CONTEXT: &str = "Modbus:noAddressCheck";

/// Niagara BModbusConfig common settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModbusConfig {
    pub override_network: bool,
    pub float_byte_order: DataByteOrder,
    pub long_byte_order: DataByteOrder,
}

impl Default for ModbusConfig {
    fn default() -> Self {
        Self {
            override_network: false,
            // The enum's own DEFAULT is order1032, but BModbusConfig properties
            // explicitly default both numeric types to order3210.
            float_byte_order: DataByteOrder::Order3210,
            long_byte_order: DataByteOrder::Order3210,
        }
    }
}

/// Niagara BModbusClientConfig extends BModbusConfig.
impl ModbusClientConfig {
    /// BModbusClientDevice.isPresetMultiple/isForceMultiple and numeric
    /// conversion use device overrides only when overrideNetwork is enabled.
    pub const fn effective_write_flags(
        self, network_use_force_multiple_coil: bool,
        network_use_preset_multiple_register: bool,
    ) -> (bool, bool) {
        if self.common.override_network {
            (self.use_force_multiple_coil, self.use_preset_multiple_register)
        } else {
            (network_use_force_multiple_coil, network_use_preset_multiple_register)
        }
    }

    pub const fn effective_data_order(
        self, network: crate::profiles::ModbusDataOrderConfig,
    ) -> crate::profiles::ModbusDataOrderConfig {
        if self.common.override_network {
            crate::profiles::ModbusDataOrderConfig {
                long_byte_order: self.common.long_byte_order,
                float_byte_order: self.common.float_byte_order,
            }
        } else {
            network
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModbusClientConfig {
    pub common: ModbusConfig,
    pub use_force_multiple_coil: bool,
    pub use_preset_multiple_register: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PingRegisterType {
    #[default]
    Holding,
    Input,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollFrequency {
    pub tag: String,
}

impl Default for PollFrequency {
    fn default() -> Self {
        Self {
            tag: "normal".to_owned(),
        }
    }
}

impl PollFrequency {
    /// Convert Niagara's BPollFrequency enum tag into the Station scheduler
    /// rate bucket. Intervals remain properties of the network Poll Scheduler.
    pub fn rate(&self) -> Result<crate::poll_scheduler::PollRate, crate::poll_scheduler::PollSchedulerError> {
        crate::poll_scheduler::PollRate::from_tag(&self.tag)
    }
}

/// Defaults recovered from BModbusClientDevice's property initializer.
pub fn effective_client_data_order(
    device: ModbusClientConfig,
    network: crate::profiles::ModbusDataOrderConfig,
    data_type: crate::point_data::NiagaraDataType,
) -> DataByteOrder {
    device.effective_data_order(network).for_data_type(data_type)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientDeviceConfig {
    pub device_address: u8,
    pub modbus: ModbusClientConfig,
    pub ping_address: FlexAddress,
    pub ping_address_data_type: DataType,
    pub ping_address_register_type: PingRegisterType,
    pub poll_frequency: PollFrequency,
    pub input_register_base_address: FlexAddress,
    pub holding_register_base_address: FlexAddress,
    pub coil_status_base_address: FlexAddress,
    pub input_status_base_address: FlexAddress,
    pub poll_config: PollConfigTable,
}

impl Default for ClientDeviceConfig {
    fn default() -> Self {
        Self {
            device_address: 1,
            modbus: ModbusClientConfig::default(),
            ping_address: FlexAddress::default(),
            ping_address_data_type: DataType::Integer,
            ping_address_register_type: PingRegisterType::Holding,
            poll_frequency: PollFrequency::default(),
            input_register_base_address: FlexAddress::default(),
            holding_register_base_address: FlexAddress::default(),
            coil_status_base_address: FlexAddress::default(),
            input_status_base_address: FlexAddress::default(),
            poll_config: PollConfigTable::default(),
        }
    }
}

/// Failure while constructing Niagara BModbusClientDevice's status-monitor read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PingRequestError {
    InvalidAddress(crate::AddressError),
    AddressOutOfRange(i32),
}

/// Build the exact read request used by Niagara BModbusClientDevice.doPing().
/// Long and Float occupy two registers; Integer, SignedInteger and
/// UnsignedLong occupy one. The configured monitor register family selects
/// FC03 (holding) or FC04 (input).
pub fn build_ping_request(config: &ClientDeviceConfig) -> Result<crate::protocol::ReadRequest, PingRequestError> {
    let address = config.ping_address.data_address()
        .map_err(PingRequestError::InvalidAddress)?;
    let start_address = u16::try_from(address)
        .map_err(|_| PingRequestError::AddressOutOfRange(address))?;
    let quantity = match config.ping_address_data_type {
        DataType::Long | DataType::Float => 2,
        DataType::Integer | DataType::SignedInteger | DataType::UnsignedLong => 1,
    };
    let function_code = match config.ping_address_register_type {
        PingRegisterType::Holding => 3,
        PingRegisterType::Input => 4,
    };
    Ok(crate::protocol::ReadRequest::new(
        config.device_address, function_code, start_address, quantity,
    ))
}

impl ClientDeviceConfig {
    /// Mirrors getRegisterBaseAddressFromType().
    pub fn register_base_address(&self, kind: RegisterKind) -> Result<i32, crate::AddressError> {
        let address = match kind {
            RegisterKind::HoldingRegister => &self.holding_register_base_address,
            RegisterKind::InputRegister => &self.input_register_base_address,
            RegisterKind::DiscreteCoil => &self.coil_status_base_address,
            RegisterKind::DiscreteInput => &self.input_status_base_address,
        };
        address.data_address()
    }
}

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
    InvalidStartAddress,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollConfigTransportError {
    Config(PollConfigError),
    Transport(crate::poll_group::PollGroupTransportError),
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

/// A Niagara client proxy point projected into the optimum poll planner.
/// register_span is 1 for ordinary/bit points, 2 for Long/Float numeric points,
/// and numberRegisters for String points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptimumPollPoint {
    pub register_kind: RegisterKind,
    pub absolute_data_address: i32,
    pub register_span: u16,
}

impl OptimumPollPoint {
    pub const fn single(register_kind: RegisterKind, absolute_data_address: i32) -> Self {
        Self {
            register_kind,
            absolute_data_address,
            register_span: 1,
        }
    }

    pub const fn numeric(
        register_kind: RegisterKind,
        absolute_data_address: i32,
        data_type: DataType,
    ) -> Self {
        let register_span = match data_type {
            DataType::Long | DataType::Float => 2,
            DataType::Integer | DataType::SignedInteger | DataType::UnsignedLong => 1,
        };
        Self {
            register_kind,
            absolute_data_address,
            register_span,
        }
    }

    pub const fn string(
        register_kind: RegisterKind,
        absolute_data_address: i32,
        number_registers: u16,
    ) -> Self {
        Self {
            register_kind,
            absolute_data_address,
            register_span: if number_registers == 0 { 1 } else { number_registers },
        }
    }
}

/// Mirrors BModbusClientDevice.getOptimumDevicePollConfigEntryList().
/// Addresses are grouped separately by register kind; only contiguous runs of
/// two or more addresses produce poll entries. Isolated addresses are omitted.
pub fn build_optimum_poll_config(
    points: &[OptimumPollPoint],
) -> Result<Vec<PollConfigEntry>, PollConfigError> {
    let register_kinds = [
        RegisterKind::HoldingRegister,
        RegisterKind::InputRegister,
        RegisterKind::DiscreteCoil,
        RegisterKind::DiscreteInput,
    ];
    let mut result = Vec::new();

    for register_kind in register_kinds {
        let mut addresses = Vec::new();
        for point in points.iter().filter(|point| point.register_kind == register_kind) {
            let span = point.register_span.max(1);
            for offset in 0..span {
                addresses.push(point.absolute_data_address.wrapping_add(i32::from(offset)));
            }
        }
        addresses.sort_unstable();

        let mut index = 0;
        while index < addresses.len() {
            let start = addresses[index];
            let mut run_length = 1usize;
            let mut cursor = index + 1;
            while cursor < addresses.len() {
                let delta = addresses[cursor].wrapping_sub(addresses[cursor - 1]);
                if delta > 1 {
                    break;
                }
                // Niagara advances over duplicate addresses without counting
                // them as another register in the contiguous run.
                if delta == 1 {
                    run_length += 1;
                }
                cursor += 1;
            }

            if run_length > 1 {
                let base: i32 = match register_kind {
                    RegisterKind::HoldingRegister => 40_001,
                    RegisterKind::InputRegister => 30_001,
                    RegisterKind::DiscreteCoil => 1,
                    RegisterKind::DiscreteInput => 10_001,
                };
                let reference = base.wrapping_add(start);
                let mut address =
                    FlexAddress::new(AddressFormat::Modbus, reference.to_string());
                address.set_address_from_int(reference);
                let count = u16::try_from(run_length)
                    .map_err(|_| PollConfigError::ConsecutivePointsOutOfRange(u16::MAX))?;
                result.push(PollConfigEntry::new(
                    true,
                    register_kind,
                    address,
                    count,
                    1,
                )?);
            }
            index = cursor;
        }
    }
    Ok(result)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollConfigTable {
    entries: Vec<PollConfigEntry>,
}

impl PollConfigTable {
    pub fn entries(&self) -> &[PollConfigEntry] {
        &self.entries
    }

    /// Materialize the Station-owned Niagara poll table into the exact work
    /// items consumed by BModbusClientPollGroup. Disabled rows are retained:
    /// the scheduler, not the table adapter, owns their Noop semantics.
    /// Invalid addresses fail the whole snapshot rather than silently
    /// dropping a configured poll row.
    pub fn to_poll_group_items(
        &self,
        device_attached: bool,
    ) -> Result<Vec<crate::poll_group::PollGroupItem>, PollConfigError> {
        self.entries.iter().map(|entry| {
            let address = entry.start_address.data_address()
                .map_err(|_| PollConfigError::InvalidStartAddress)?;
            let start_address = u32::try_from(address)
                .map_err(|_| PollConfigError::InvalidStartAddress)?;
            Ok(crate::poll_group::PollGroupItem::Device(
                crate::poll_group::DevicePollWork {
                    enabled: entry.enabled,
                    device_attached,
                    register_kind: entry.register_kind,
                    start_address,
                    consecutive_points: entry.consecutive_points_to_poll,
                    read_group_size: u16::from(entry.read_group_size),
                },
            ))
        }).collect()
    }

    /// Full Niagara table → scheduler → Modbus request bridge. Each table row
    /// becomes one independently ordered transport plan; the caller can enqueue
    /// plans on the TCP transaction lane or the serial half-duplex cursor.
    pub fn to_poll_group_transport_plans(
        &self,
        device_attached: bool,
        mode: crate::runtime::ClientWireMode,
        unit_id: u8,
    ) -> Result<Vec<crate::poll_group::PollGroupTransportPlan>, PollConfigTransportError> {
        self.to_poll_group_items(device_attached)
            .map_err(PollConfigTransportError::Config)?
            .iter()
            .map(|item| crate::poll_group::plan_poll_group_transport(item, mode, unit_id)
                .map_err(PollConfigTransportError::Transport))
            .collect()
    }

    /// Niagara getDevicePollConfigList(): return an owned snapshot so callers
    /// cannot mutate the Station-owned table outside its command boundary.
    pub fn device_poll_config_list(&self) -> Vec<PollConfigEntry> {
        self.entries.clone()
    }

    /// Niagara getPossible*PollEntries() counterparts: include enabled and
    /// disabled entries of the requested register family for editor selection.
    pub fn possible_entries(&self, register_kind: RegisterKind) -> Vec<&PollConfigEntry> {
        self.entries.iter().filter(|entry| entry.register_kind == register_kind).collect()
    }

    pub fn possible_input_register_poll_entries(&self) -> Vec<&PollConfigEntry> {
        self.possible_entries(RegisterKind::InputRegister)
    }

    pub fn possible_holding_register_poll_entries(&self) -> Vec<&PollConfigEntry> {
        self.possible_entries(RegisterKind::HoldingRegister)
    }

    pub fn possible_binary_coil_poll_entries(&self) -> Vec<&PollConfigEntry> {
        self.possible_entries(RegisterKind::DiscreteCoil)
    }

    pub fn possible_binary_input_poll_entries(&self) -> Vec<&PollConfigEntry> {
        self.possible_entries(RegisterKind::DiscreteInput)
    }

    /// Niagara isRegisterDevicePolled(): only enabled intervals satisfy a
    /// point's poll requirement; disabled editor rows do not count.
    pub fn is_register_device_polled(
        &self,
        register_kind: RegisterKind,
        start_address: i32,
        number_of_points: u16,
    ) -> Option<&PollConfigEntry> {
        let requested_end = start_address
            .checked_add(i32::from(number_of_points))?
            .checked_sub(1)?;
        self.entries.iter().find(|entry| {
            if !entry.enabled || entry.register_kind != register_kind {
                return false;
            }
            let Ok(entry_start) = entry.start_address.data_address() else {
                return false;
            };
            let Some(entry_end) = entry.end_address_inclusive() else {
                return false;
            };
            start_address >= entry_start && requested_end <= entry_end
        })
    }

    pub fn add_entry(&mut self, entry: PollConfigEntry) {
        self.entries.push(entry);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Niagara setDevicePollConfigList(): replace the complete table snapshot.
    pub fn set_device_poll_config_list(&mut self, entries: Vec<PollConfigEntry>) {
        self.entries = entries;
    }

    /// Niagara clearEntries()/doClear() command target.
    pub fn clear_entries(&mut self) {
        self.clear();
    }

    /// Mirrors the table's active/possible entry selectors: enabled + register kind.
    pub fn active_entries(&self, register_kind: RegisterKind) -> Vec<&PollConfigEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.enabled && entry.register_kind == register_kind)
            .collect()
    }

    pub fn active_input_register_poll_entries(&self) -> Vec<&PollConfigEntry> {
        self.active_entries(RegisterKind::InputRegister)
    }

    pub fn active_holding_register_poll_entries(&self) -> Vec<&PollConfigEntry> {
        self.active_entries(RegisterKind::HoldingRegister)
    }

    pub fn active_binary_coil_poll_entries(&self) -> Vec<&PollConfigEntry> {
        self.active_entries(RegisterKind::DiscreteCoil)
    }

    pub fn active_binary_input_poll_entries(&self) -> Vec<&PollConfigEntry> {
        self.active_entries(RegisterKind::DiscreteInput)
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
    fn client_device_config_defaults_match_niagara_initializers() {
        let config = ClientDeviceConfig::default();
        assert_eq!(config.device_address, 1);
        assert!(!config.modbus.common.override_network);
        assert_eq!(config.modbus.common.float_byte_order, DataByteOrder::Order3210);
        assert_eq!(config.modbus.common.long_byte_order, DataByteOrder::Order3210);
        assert!(!config.modbus.use_force_multiple_coil);
        assert!(!config.modbus.use_preset_multiple_register);
        assert_eq!(config.ping_address, FlexAddress::new(AddressFormat::Hex, "0"));
        assert_eq!(config.ping_address_data_type, DataType::Integer);
        assert_eq!(config.ping_address_register_type, PingRegisterType::Holding);
        assert_eq!(config.poll_frequency, PollFrequency::default());
    }

    #[test]
    fn register_base_address_uses_the_matching_niagara_device_property() {
        let config = ClientDeviceConfig {
            holding_register_base_address: FlexAddress::new(AddressFormat::Modbus, "40011"),
            input_register_base_address: FlexAddress::new(AddressFormat::Modbus, "30021"),
            ..ClientDeviceConfig::default()
        };
        assert_eq!(
            config.register_base_address(RegisterKind::HoldingRegister).unwrap(),
            10
        );
        assert_eq!(
            config.register_base_address(RegisterKind::InputRegister).unwrap(),
            20
        );
    }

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
            let mut entry = PollConfigEntry {
                start_address: FlexAddress::new(AddressFormat::Modbus, address),
                ..PollConfigEntry::default()
            };
            entry.validate_address();
            assert_eq!(entry.register_kind, expected);
        }
    }

    #[test]
    fn address_validation_leaves_unclassified_2x_band_unchanged() {
        let mut entry = PollConfigEntry {
            start_address: FlexAddress::new(AddressFormat::Modbus, "25000"),
            ..PollConfigEntry::default()
        };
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
        assert!(PollConfigTable::find_covering_entry(std::slice::from_ref(&entry), 2, 6).is_some());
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
    fn poll_table_materializes_every_row_for_the_niagara_poll_group_scheduler() {
        let enabled = PollConfigEntry::new(
            true,
            RegisterKind::InputRegister,
            FlexAddress::new(AddressFormat::Modbus, "30011"),
            6,
            2,
        ).unwrap();
        let disabled = PollConfigEntry::new(
            false,
            RegisterKind::DiscreteCoil,
            FlexAddress::new(AddressFormat::Modbus, "00021"),
            4,
            1,
        ).unwrap();
        let mut table = PollConfigTable::default();
        table.set_device_poll_config_list(vec![enabled, disabled]);

        let items = table.to_poll_group_items(true).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], crate::poll_group::PollGroupItem::Device(
            crate::poll_group::DevicePollWork {
                enabled: true,
                device_attached: true,
                register_kind: RegisterKind::InputRegister,
                start_address: 10,
                consecutive_points: 6,
                read_group_size: 2,
            },
        ));
        assert_eq!(items[1], crate::poll_group::PollGroupItem::Device(
            crate::poll_group::DevicePollWork {
                enabled: false,
                device_attached: true,
                register_kind: RegisterKind::DiscreteCoil,
                start_address: 20,
                consecutive_points: 4,
                read_group_size: 1,
            },
        ));
        assert_eq!(
            crate::poll_group::plan_poll_group(&items[0]).unwrap(),
            vec![crate::poll_group::PollGroupAction::ReadRegisters {
                function_code: 4,
                start_address: 10,
                quantity: 6,
                read_group_size: 2,
            }, crate::poll_group::PollGroupAction::DeliverDevicePollToProxies],
        );
        assert_eq!(
            crate::poll_group::plan_poll_group(&items[1]).unwrap(),
            vec![crate::poll_group::PollGroupAction::Noop],
        );
    }

    #[test]
    fn poll_table_builds_ordered_wire_plans_for_register_and_status_rows() {
        let register = PollConfigEntry::new(
            true, RegisterKind::HoldingRegister,
            FlexAddress::new(AddressFormat::Modbus, "40001"), 8, 2,
        ).unwrap();
        let status = PollConfigEntry::new(
            true, RegisterKind::DiscreteInput,
            FlexAddress::new(AddressFormat::Modbus, "10011"), 5, 1,
        ).unwrap();
        let mut table = PollConfigTable::default();
        table.set_device_poll_config_list(vec![register, status]);

        let plans = table.to_poll_group_transport_plans(
            true, crate::runtime::ClientWireMode::TcpOrRtu, 17,
        ).unwrap();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].wire_requests, vec![
            crate::protocol::ReadRequest::new(17, 3, 0, 8),
        ]);
        assert_eq!(plans[1].wire_requests, vec![
            crate::protocol::ReadRequest::new(17, 2, 10, 5),
        ]);
        assert_eq!(plans[0].actions.last(), Some(
            &crate::poll_group::PollGroupAction::DeliverDevicePollToProxies,
        ));
    }

    #[test]
    fn poll_table_transport_planning_preserves_disabled_rows_as_noop_plans() {
        let disabled = PollConfigEntry::new(
            false, RegisterKind::HoldingRegister,
            FlexAddress::new(AddressFormat::Modbus, "40001"), 4, 1,
        ).unwrap();
        let mut table = PollConfigTable::default();
        table.set_device_poll_config_list(vec![disabled]);
        let plans = table.to_poll_group_transport_plans(
            true, crate::runtime::ClientWireMode::TcpOrRtu, 1,
        ).unwrap();
        assert_eq!(plans.len(), 1);
        assert!(plans[0].wire_requests.is_empty());
        assert_eq!(plans[0].actions, vec![crate::poll_group::PollGroupAction::Noop]);
    }

    #[test]
    fn poll_table_materialization_is_atomic_when_a_row_has_an_invalid_address() {
        let valid = PollConfigEntry::new(
            true,
            RegisterKind::HoldingRegister,
            FlexAddress::new(AddressFormat::Modbus, "40001"),
            2,
            1,
        ).unwrap();
        let invalid = PollConfigEntry {
            start_address: FlexAddress::new(AddressFormat::Hex, "not-hex"),
            ..PollConfigEntry::default()
        };
        let mut table = PollConfigTable::default();
        table.set_device_poll_config_list(vec![valid, invalid]);
        assert_eq!(
            table.to_poll_group_items(true).unwrap_err(),
            PollConfigError::InvalidStartAddress,
        );
    }

    #[test]
    fn poll_table_niagara_accessors_preserve_possible_active_and_list_semantics() {
        let enabled = PollConfigEntry::new(
            true,
            RegisterKind::HoldingRegister,
            FlexAddress::new(AddressFormat::Modbus, "40001"),
            10,
            1,
        ).unwrap();
        let disabled = PollConfigEntry::new(
            false,
            RegisterKind::HoldingRegister,
            FlexAddress::new(AddressFormat::Modbus, "40021"),
            5,
            1,
        ).unwrap();
        let mut table = PollConfigTable::default();
        table.set_device_poll_config_list(vec![enabled.clone(), disabled.clone()]);

        assert_eq!(table.device_poll_config_list(), vec![enabled.clone(), disabled.clone()]);
        assert_eq!(table.possible_holding_register_poll_entries().len(), 2);
        assert_eq!(table.active_entries(RegisterKind::HoldingRegister).len(), 1);
        assert_eq!(table.active_holding_register_poll_entries().len(), 1);
        assert!(table.active_input_register_poll_entries().is_empty());
        assert!(table.active_binary_coil_poll_entries().is_empty());
        assert!(table.active_binary_input_poll_entries().is_empty());
        assert!(table.is_register_device_polled(RegisterKind::HoldingRegister, 2, 4).is_some());
        assert!(table.is_register_device_polled(RegisterKind::HoldingRegister, 20, 2).is_none());

        table.clear_entries();
        assert!(table.entries().is_empty());
    }

    #[test]
    fn optimum_poll_planner_groups_contiguous_addresses_by_register_type() {
        let points = [
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 0),
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 1),
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 2),
            OptimumPollPoint::single(RegisterKind::InputRegister, 0),
            OptimumPollPoint::single(RegisterKind::InputRegister, 1),
            OptimumPollPoint::single(RegisterKind::DiscreteCoil, 7),
        ];
        let entries = build_optimum_poll_config(&points).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].start_address.address(), "40001");
        assert_eq!(entries[0].consecutive_points_to_poll, 3);
        assert_eq!(entries[1].start_address.address(), "30001");
        assert_eq!(entries[1].consecutive_points_to_poll, 2);
    }

    #[test]
    fn optimum_poll_planner_expands_long_float_and_string_spans() {
        let points = [
            OptimumPollPoint::numeric(
                RegisterKind::HoldingRegister,
                10,
                DataType::Float,
            ),
            OptimumPollPoint::string(RegisterKind::HoldingRegister, 12, 3),
        ];
        let entries = build_optimum_poll_config(&points).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].start_address.address(), "40011");
        assert_eq!(entries[0].consecutive_points_to_poll, 5);
    }

    #[test]
    fn optimum_poll_planner_skips_duplicate_addresses_like_niagara() {
        let points = [
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 0),
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 0),
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 1),
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 2),
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 2),
        ];
        let entries = build_optimum_poll_config(&points).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].start_address.address(), "40001");
        assert_eq!(entries[0].consecutive_points_to_poll, 3);
    }

    #[test]
    fn optimum_poll_planner_omits_isolated_addresses_and_splits_gaps() {
        let points = [
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 0),
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 4),
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 5),
            OptimumPollPoint::single(RegisterKind::HoldingRegister, 9),
        ];
        let entries = build_optimum_poll_config(&points).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].start_address.address(), "40005");
        assert_eq!(entries[0].consecutive_points_to_poll, 2);
    }

    #[test]
    fn comm_status_codes_match_niagara_negative_statuses() {
        assert_eq!(CommStatus::from_error_code(-2).display_value(), "okNotActive");
        assert_eq!(CommStatus::from_error_code(-6).display_value(), "down");
        assert_eq!(CommStatus::from_error_code(2).display_value(), "2:illegalDataAddress");
    }
}


#[cfg(test)]
mod ping_request_tests {
    use super::*;
    use crate::AddressFormat;

    #[test]
    fn ping_request_uses_device_address_register_family_and_numeric_width() {
        let mut config = ClientDeviceConfig {
            device_address: 17,
            ping_address: FlexAddress::new(AddressFormat::Decimal, "123"),
            ..ClientDeviceConfig::default()
        };
        let request = build_ping_request(&config).unwrap();
        assert_eq!(request.unit_id, 17);
        assert_eq!(request.function_code, 3);
        assert_eq!(request.start_address, 123);
        assert_eq!(request.quantity, 1);

        config.ping_address_data_type = DataType::Float;
        config.ping_address_register_type = PingRegisterType::Input;
        let request = build_ping_request(&config).unwrap();
        assert_eq!(request.function_code, 4);
        assert_eq!(request.quantity, 2);
    }

    #[test]
    fn ping_request_rejects_addresses_outside_modbus_wire_range() {
        let config = ClientDeviceConfig {
            ping_address: FlexAddress::new(AddressFormat::Decimal, "65536"),
            ..ClientDeviceConfig::default()
        };
        assert_eq!(build_ping_request(&config), Err(PingRequestError::AddressOutOfRange(65536)));
    }
}

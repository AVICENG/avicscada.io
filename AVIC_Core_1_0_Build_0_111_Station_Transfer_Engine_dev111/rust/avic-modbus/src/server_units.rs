//! Niagara Modbus slave-device routing by Unit ID.
//! The TCP slave network resolves each request's Unit ID to one configured
//! device; each device owns its own register image and Station point bindings.

use std::collections::BTreeMap;

use crate::server::ServerDeviceMemory;
use crate::station_bridge::StationModbusBridge;

pub struct ServerUnitDevice {
    pub unit_id: u8,
    pub enabled: bool,
    pub memory: ServerDeviceMemory,
    pub bridge: StationModbusBridge,
}

impl ServerUnitDevice {
    pub fn read_station_point(
        &self, station_point_id: u64,
    ) -> Result<crate::server_points::ServerPointValue, crate::station_bridge::BridgeError> {
        self.bridge.read_server_point_from_memory(&self.memory, station_point_id)
    }

    pub fn publish_station_value(
        &mut self, station_point_id: u64, value: crate::server_points::ServerPointValue,
    ) -> Result<(), crate::station_bridge::BridgeError> {
        self.bridge.publish_server_point_value_to_memory(&mut self.memory, station_point_id, value)
    }

    pub fn publish_station_bytes(
        &mut self, station_point_id: u64, value: &[u8],
    ) -> Result<(), crate::station_bridge::BridgeError> {
        self.bridge.publish_server_point_bytes_to_memory(&mut self.memory, station_point_id, value)
    }

    /// Read the String Record descriptor shown by Niagara File Manager.
    pub fn get_string_record(
        &self, file_number: u16, start_record: u16,
    ) -> Result<crate::file_manager::FileRecordDescriptor, crate::file_manager::FileManagerError> {
        crate::file_manager::StationFileManager::get(&self.memory, file_number, start_record)
    }

    /// List String Record components for this Unit ID only.
    pub fn list_string_records(&self) -> Vec<crate::file_manager::FileRecordDescriptor> {
        crate::file_manager::StationFileManager::list(&self.memory)
    }

    /// Read an FC20 range from this Unit ID's Station-owned File Manager image.
    pub fn read_file_records(
        &self, file_number: u16, start_record: u16, record_count: u16,
    ) -> Result<Vec<u8>, crate::file_manager::FileManagerError> {
        crate::file_manager::StationFileManager::read(
            &self.memory, file_number, start_record, record_count,
        )
    }

    /// Station Device Manager File Manager: create a String Record and
    /// its FC20/FC21 image in the Unit-ID-owned memory transaction.
    pub fn create_string_record(
        &mut self,
        file_number: u16,
        start_record: u16,
        record_length: u16,
        padding: Option<Vec<u8>>,
        write_on_input_change: bool,
    ) -> Result<crate::file_manager::FileRecordDescriptor, crate::file_manager::FileManagerError> {
        crate::file_manager::StationFileManager::create_string_record(
            &mut self.memory, file_number, start_record, record_length,
            padding, write_on_input_change,
        )
    }

    pub fn remove_string_record(
        &mut self, file_number: u16, start_record: u16,
    ) -> Result<(), crate::file_manager::FileManagerError> {
        crate::file_manager::StationFileManager::remove_string_record(
            &mut self.memory, file_number, start_record,
        )
    }

    pub fn replace_string_record(
        &mut self,
        file_number: u16,
        old_start_record: u16,
        new_start_record: u16,
        new_record_length: u16,
        padding: Option<Vec<u8>>,
        write_on_input_change: bool,
    ) -> Result<crate::file_manager::FileRecordDescriptor, crate::file_manager::FileManagerError> {
        crate::file_manager::StationFileManager::replace_string_record(
            &mut self.memory, file_number, old_start_record, new_start_record,
            new_record_length, padding, write_on_input_change,
        )
    }

    /// Return a revision-fenced write intent for the Station command pipeline.
    pub fn prepare_string_record_input_write(
        &mut self,
        file_number: u16,
        start_record: u16,
        value: impl Into<String>,
        encoded_input: &[u8],
    ) -> Result<Option<crate::file_manager::FileRecordWriteIntent>, crate::file_manager::FileManagerError> {
        crate::file_manager::StationFileManager::set_input(
            &mut self.memory, file_number, start_record, value, encoded_input,
        )
    }

    /// Commit only after the caller has completed command admission and the
    /// transport has acknowledged the exact intent revision.
    pub fn complete_string_record_input_write(
        &mut self,
        intent: &crate::file_manager::FileRecordWriteIntent,
    ) -> Result<(), crate::file_manager::FileManagerError> {
        crate::file_manager::StationFileManager::complete_input_write(&mut self.memory, intent)
    }

    /// Apply a remote FC21 image update after the dispatcher admission gate.
    pub fn apply_file_record_write(
        &mut self, file_number: u16, start_record: u16, record_count: u16, bytes: &[u8],
    ) -> Result<Vec<u8>, crate::file_manager::FileManagerError> {
        crate::file_manager::StationFileManager::apply_remote_write(
            &mut self.memory, file_number, start_record, record_count, bytes,
        )
    }

    pub fn persisted_snapshot(&self) -> crate::server::ServerPersistedImage {
        self.memory.persisted_snapshot()
    }

    pub fn from_config(
        config: crate::profiles::ServerDeviceConfig,
        bridge: StationModbusBridge,
        enabled: bool,
        persisted: Option<&crate::server::ServerPersistedImage>,
    ) -> Result<Self, crate::server::ServerMemoryError> {
        Self::from_config_with_network(
            config, bridge, enabled, persisted,
            &crate::profiles::ModbusDataOrderConfig::default(),
        )
    }

    pub fn from_config_with_network(
        config: crate::profiles::ServerDeviceConfig,
        mut bridge: StationModbusBridge,
        enabled: bool,
        persisted: Option<&crate::server::ServerPersistedImage>,
        network_order: &crate::profiles::ModbusDataOrderConfig,
    ) -> Result<Self, crate::server::ServerMemoryError> {
        bridge.apply_server_network_data_order(network_order);
        let memory = match persisted {
            Some(image) => crate::server::ServerDeviceMemory::from_ranges_with_persisted(
                config.holding_registers, config.input_registers,
                config.coils, config.discrete_inputs, image,
            )?,
            None => crate::server::ServerDeviceMemory::from_ranges(
                config.holding_registers, config.input_registers,
                config.coils, config.discrete_inputs,
            ),
        };
        Ok(Self { unit_id: config.device_address, enabled, memory, bridge })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerUnitRegistryError {
    DuplicateUnitId(u8),
}

#[derive(Default)]
pub struct ServerUnitRegistry {
    devices: BTreeMap<u8, ServerUnitDevice>,
    diagnostics: BTreeMap<u8, crate::diagnostics::DeviceCommunicationCounters>,
}

impl ServerUnitRegistry {
    pub fn register(&mut self, device: ServerUnitDevice) -> Result<(), ServerUnitRegistryError> {
        if self.devices.contains_key(&device.unit_id) {
            return Err(ServerUnitRegistryError::DuplicateUnitId(device.unit_id));
        }
        let unit_id = device.unit_id;
        self.devices.insert(unit_id, device);
        self.diagnostics.entry(unit_id).or_default();
        Ok(())
    }

    /// Atomically reserve the Unit ID in the Niagara server network's
    /// duplicate-address set before exposing the device to request routing.
    pub fn register_with_network(
        &mut self,
        network: &mut crate::server_network::ServerNetworkRuntime,
        device: ServerUnitDevice,
    ) -> Result<(), ServerUnitRegistryError> {
        if self.devices.contains_key(&device.unit_id) {
            return Err(ServerUnitRegistryError::DuplicateUnitId(device.unit_id));
        }
        let address = i32::from(device.unit_id);
        if !network.is_unique_device_address(address) {
            return Err(ServerUnitRegistryError::DuplicateUnitId(device.unit_id));
        }
        if !network.add_device_address(address) {
            return Err(ServerUnitRegistryError::DuplicateUnitId(device.unit_id));
        }
        if let Err(error) = self.register(device) {
            network.remove_device_address(address);
            return Err(error);
        }
        Ok(())
    }

    pub fn remove(&mut self, unit_id: u8) -> Option<ServerUnitDevice> {
        let removed = self.devices.remove(&unit_id);
        if removed.is_some() { self.diagnostics.remove(&unit_id); }
        removed
    }

    /// Remove the routing entry and release the address only when Niagara
    /// has not marked this device as the duplicate-address fault owner.
    pub fn remove_with_network(
        &mut self,
        network: &mut crate::server_network::ServerNetworkRuntime,
        unit_id: u8,
        duplicate_address_fault: bool,
    ) -> Option<ServerUnitDevice> {
        let removed = self.remove(unit_id);
        if removed.is_some() {
            network.remove_device_if_not_duplicate_fault(i32::from(unit_id), duplicate_address_fault);
        }
        removed
    }

    /// Niagara network data-order property propagation for every child
    /// ServerDevice. The register image remains intact; only proxy codecs change.
    pub fn apply_network_data_order(
        &mut self,
        order: &crate::profiles::ModbusDataOrderConfig,
    ) {
        for device in self.devices.values_mut() {
            device.bridge.apply_server_network_data_order(order);
        }
    }

    pub fn get(&self, unit_id: u8) -> Option<&ServerUnitDevice> {
        self.devices.get(&unit_id)
    }

    pub fn get_mut(&mut self, unit_id: u8) -> Option<&mut ServerUnitDevice> {
        self.devices.get_mut(&unit_id)
    }

    /// Count requests only for configured, enabled Unit IDs reaching Station dispatch.
    pub fn record_request(&mut self, unit_id: u8) {
        if self.devices.get(&unit_id).is_some_and(|device| device.enabled) {
            self.diagnostics.entry(unit_id).or_default().record_request();
        }
    }

    pub fn record_timeout(&mut self, unit_id: u8) {
        if let Some(counters) = self.diagnostics.get_mut(&unit_id) { counters.record_timeout(); }
    }

    pub fn device_diagnostics(&self, unit_id: u8) -> Option<crate::diagnostics::DeviceCommunicationCounters> {
        self.diagnostics.get(&unit_id).copied()
    }

    pub fn device_spy_snapshot(&self, unit_id: u8) -> Option<crate::diagnostics::DeviceSpySnapshot> {
        self.device_diagnostics(unit_id).map(|counters| counters.spy_snapshot())
    }

    pub fn all_device_spy_snapshots(&self) -> Vec<(u8, crate::diagnostics::DeviceSpySnapshot)> {
        self.diagnostics.iter().map(|(unit_id, counters)| (*unit_id, counters.spy_snapshot())).collect()
    }

    pub fn unit_ids(&self) -> impl Iterator<Item = u8> + '_ {
        self.devices.keys().copied()
    }

    pub fn len(&self) -> usize { self.devices.len() }
    pub fn is_empty(&self) -> bool { self.devices.is_empty() }
}

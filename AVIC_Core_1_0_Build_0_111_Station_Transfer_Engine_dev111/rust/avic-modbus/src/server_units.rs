//! Niagara Modbus slave-device routing by Unit ID.
//! The TCP slave network resolves each request's Unit ID to one configured
//! device; each device owns its own register image and Station point bindings.

use std::collections::BTreeMap;

use crate::server::ServerDeviceMemory;
use crate::station_bridge::StationModbusBridge;

#[derive(Debug, Clone, PartialEq, Eq)]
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

    /// Niagara BModbusServerStringRecord input-property transition.
    /// Returns an action payload only when writeOnInputChange is enabled.
    pub fn set_string_record_input(
        &mut self,
        file_number: u16,
        start_record: u16,
        value: impl Into<String>,
        encoded_input: &[u8],
    ) -> Result<Option<Vec<u8>>, crate::server::ServerMemoryError> {
        self.memory.set_string_record_input(file_number, start_record, value, encoded_input)
    }

    /// Complete a scheduled StringRecord write after the Station transport
    /// reports success; the memory image and persisted snapshot stay aligned.
    pub fn complete_string_record_write(
        &mut self,
        file_number: u16,
        start_record: u16,
        bytes: &[u8],
    ) -> Result<(), crate::server::ServerMemoryError> {
        self.memory.complete_string_record_write(file_number, start_record, bytes)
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerUnitRegistry {
    devices: BTreeMap<u8, ServerUnitDevice>,
}

impl ServerUnitRegistry {
    pub fn register(&mut self, device: ServerUnitDevice) -> Result<(), ServerUnitRegistryError> {
        if self.devices.contains_key(&device.unit_id) {
            return Err(ServerUnitRegistryError::DuplicateUnitId(device.unit_id));
        }
        self.devices.insert(device.unit_id, device);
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
        self.devices.remove(&unit_id)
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

    pub fn get(&self, unit_id: u8) -> Option<&ServerUnitDevice> {
        self.devices.get(&unit_id)
    }

    pub fn get_mut(&mut self, unit_id: u8) -> Option<&mut ServerUnitDevice> {
        self.devices.get_mut(&unit_id)
    }

    pub fn unit_ids(&self) -> impl Iterator<Item = u8> + '_ {
        self.devices.keys().copied()
    }

    pub fn len(&self) -> usize { self.devices.len() }
    pub fn is_empty(&self) -> bool { self.devices.is_empty() }
}

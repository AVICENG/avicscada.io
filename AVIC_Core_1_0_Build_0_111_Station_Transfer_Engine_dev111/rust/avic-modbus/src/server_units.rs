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

    pub fn remove(&mut self, unit_id: u8) -> Option<ServerUnitDevice> {
        self.devices.remove(&unit_id)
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

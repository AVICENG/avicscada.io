//! Niagara BModbusServerNetwork lifecycle and device-address registry.
//! Mirrors startComm/stopComm, initializeNetwork/cleanupNetwork, and the
//! duplicate slave-address set. Transport sockets are owned by Rust adapters.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerNetworkPhase {
    Stopped,
    Starting,
    Active,
    Stopping,
    Faulted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerNetworkError {
    InitializationFailed,
    InvalidTransition { from: ServerNetworkPhase, operation: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerNetworkRuntime {
    phase: ServerNetworkPhase,
    network_initialized: bool,
    comm_active: bool,
    device_addresses: BTreeSet<i32>,
}

impl Default for ServerNetworkRuntime {
    fn default() -> Self {
        Self { phase: ServerNetworkPhase::Stopped, network_initialized: false,
            comm_active: false, device_addresses: BTreeSet::new() }
    }
}

impl ServerNetworkRuntime {
    pub fn phase(&self) -> ServerNetworkPhase { self.phase }
    pub fn is_comm_active(&self, base_network_active: bool) -> bool {
        self.comm_active && base_network_active
    }
    pub fn is_initialized(&self) -> bool { self.network_initialized }

    /// Niagara startComm first delegates to base network, then skips helper
    /// startup when disabled/down/faulted; otherwise initializes once.
    pub fn start_comm(&mut self, enabled: bool, base_down: bool, base_fault: bool) -> Result<(), ServerNetworkError> {
        if self.phase == ServerNetworkPhase::Active && self.network_initialized { return Ok(()); }
        self.phase = ServerNetworkPhase::Starting;
        if !enabled || base_down || base_fault {
            self.phase = ServerNetworkPhase::Stopped;
            return Ok(());
        }
        if !self.network_initialized {
            self.start_helpers();
            self.network_initialized = true;
        }
        self.phase = ServerNetworkPhase::Active;
        Ok(())
    }

    /// Niagara cleanup is idempotent and only stops helpers when initialized.
    pub fn stop_comm(&mut self) {
        self.phase = ServerNetworkPhase::Stopping;
        if self.network_initialized { self.stop_helpers(); self.network_initialized = false; }
        self.phase = ServerNetworkPhase::Stopped;
    }

    pub fn mark_faulted(&mut self) {
        self.stop_helpers();
        self.network_initialized = false;
        self.phase = ServerNetworkPhase::Faulted;
    }

    fn start_helpers(&mut self) { self.comm_active = true; }
    fn stop_helpers(&mut self) { self.comm_active = false; }

    /// Niagara isUniqueDeviceAddress returns false when the address is already
    /// present. Callers must register only after a successful uniqueness check.
    pub fn is_unique_device_address(&self, address: i32) -> bool {
        !self.device_addresses.contains(&address)
    }
    pub fn add_device_address(&mut self, address: i32) -> bool {
        self.device_addresses.insert(address)
    }
    pub fn remove_device_address(&mut self, address: i32) -> bool {
        self.device_addresses.remove(&address)
    }
    pub fn registered_device_addresses(&self) -> impl Iterator<Item = i32> + '_ {
        self.device_addresses.iter().copied()
    }

    /// Duplicate-address devices remain faulted and must not release another
    /// device's reservation when removed from the Station tree.
    pub fn remove_device_if_not_duplicate_fault(&mut self, address: i32, duplicate_address_fault: bool) {
        if !duplicate_address_fault { self.remove_device_address(address); }
    }
}

/// A deterministic tree-removal plan: recurse through folders and release all
/// registered slave addresses, except devices faulted for duplicate address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerTreeNode {
    Device { address: i32, duplicate_address_fault: bool },
    Folder(Vec<ServerTreeNode>),
    Other,
}

pub fn release_removed_tree_addresses(network: &mut ServerNetworkRuntime, node: &ServerTreeNode) {
    match node {
        ServerTreeNode::Device { address, duplicate_address_fault } =>
            network.remove_device_if_not_duplicate_fault(*address, *duplicate_address_fault),
        ServerTreeNode::Folder(children) =>
            for child in children { release_removed_tree_addresses(network, child); },
        ServerTreeNode::Other => {}
    }
}

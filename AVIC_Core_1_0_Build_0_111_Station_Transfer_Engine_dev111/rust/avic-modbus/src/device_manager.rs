//! Niagara modbusCore-wb BModbusDeviceManager behavior represented as
//! Rust-owned engineering contracts. The Workbench manager's model/controller
//! split becomes a deterministic descriptor + validation plan; Station commits
//! the resulting tree mutation through its own transaction boundary.

use crate::profiles::{
    AsyncSerialDeviceConfig, SerialSlaveDeviceConfig, ServerDeviceConfig,
    TcpClientDeviceConfig, TcpGatewayConfig, TcpSlaveDeviceConfig,
};
use crate::tree::{is_legal_parent, ModbusTreeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceManagerKind {
    AsyncSerialClient,
    SerialSlave,
    TcpClient,
    TcpGateway,
    TcpSlave,
    Server,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceManagerColumn {
    Name,
    DeviceAddress,
    Status,
    TotalMessages,
    TotalCrcErrors,
    TotalLrcErrors,
    TotalTransactionIdErrors,
    TotalTimeouts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceTypeDescriptor {
    pub tree_kind: ModbusTreeKind,
    pub type_name: &'static str,
    pub display_name: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceManagerModel {
    pub manager: DeviceManagerKind,
    pub device_types: Vec<DeviceTypeDescriptor>,
    pub columns: Vec<DeviceManagerColumn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceManagerError {
    IllegalParent { child: ModbusTreeKind, parent: ModbusTreeKind },
    ZeroComponentId,
    DuplicateComponentId(u64),
    EmptyDeviceName,
    DuplicateDeviceAddress(u16),
    InvalidUnitId(u16),
    InvalidTcpPort(u16),
    UnknownParent(u64),
    ExistingComponentId(u64),
    UnknownDevice(u64),
    WrongDeviceKind { device_id: u64, expected: ModbusTreeKind, actual: ModbusTreeKind },
    DeviceHasChildren(u64),
    DuplicateDeviceRemoval(u64),
    WrongDeviceParent { device_id: u64, parent_id: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCreateRequest {
    pub component_id: u64,
    pub name: String,
    pub parent_kind: ModbusTreeKind,
    pub parent_id: u64,
    pub device_address: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCreatePlan {
    pub manager: DeviceManagerKind,
    pub component_id: u64,
    pub name: String,
    pub parent_id: u64,
    pub device_kind: ModbusTreeKind,
    pub device_address: u16,
}

impl DeviceManagerKind {
    /// Niagara BModbusDeviceManager.makeModel()/getNewTypes() equivalent.
    /// Each manager exposes only device types legal under its own network.
    pub fn model(self) -> DeviceManagerModel {
        use DeviceManagerKind::*;
        let (device_types, columns) = match self {
            AsyncSerialClient => (
                vec![DeviceTypeDescriptor { tree_kind: ModbusTreeKind::AsyncSerialDevice, type_name: "com.tridium.modbusAsync.BModbusAsyncDevice", display_name: "Modbus Async Device" }],
                vec![DeviceManagerColumn::Name, DeviceManagerColumn::DeviceAddress, DeviceManagerColumn::Status, DeviceManagerColumn::TotalMessages, DeviceManagerColumn::TotalTimeouts, DeviceManagerColumn::TotalCrcErrors, DeviceManagerColumn::TotalLrcErrors],
            ),
            SerialSlave => (
                vec![DeviceTypeDescriptor { tree_kind: ModbusTreeKind::SerialSlaveDevice, type_name: "com.tridium.modbusSlave.BModbusSlaveDevice", display_name: "Modbus Serial Slave Device" }],
                vec![DeviceManagerColumn::Name, DeviceManagerColumn::DeviceAddress, DeviceManagerColumn::Status, DeviceManagerColumn::TotalMessages, DeviceManagerColumn::TotalTimeouts, DeviceManagerColumn::TotalCrcErrors, DeviceManagerColumn::TotalLrcErrors],
            ),
            TcpClient => (
                vec![DeviceTypeDescriptor { tree_kind: ModbusTreeKind::TcpDevice, type_name: "com.tridium.modbusTcp.BModbusTcpDevice", display_name: "Modbus TCP Device" }],
                vec![DeviceManagerColumn::Name, DeviceManagerColumn::DeviceAddress, DeviceManagerColumn::Status, DeviceManagerColumn::TotalMessages, DeviceManagerColumn::TotalTimeouts, DeviceManagerColumn::TotalTransactionIdErrors],
            ),
            TcpGateway => (
                vec![DeviceTypeDescriptor { tree_kind: ModbusTreeKind::TcpGatewayDevice, type_name: "com.tridium.modbusTcp.BModbusTcpGatewayDevice", display_name: "Modbus TCP Gateway Device" }],
                vec![DeviceManagerColumn::Name, DeviceManagerColumn::DeviceAddress, DeviceManagerColumn::Status, DeviceManagerColumn::TotalMessages, DeviceManagerColumn::TotalTimeouts, DeviceManagerColumn::TotalTransactionIdErrors],
            ),
            TcpSlave => (
                vec![DeviceTypeDescriptor { tree_kind: ModbusTreeKind::TcpSlaveDevice, type_name: "com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice", display_name: "Modbus TCP Slave Device" }],
                vec![DeviceManagerColumn::Name, DeviceManagerColumn::DeviceAddress, DeviceManagerColumn::Status, DeviceManagerColumn::TotalMessages, DeviceManagerColumn::TotalTimeouts],
            ),
            Server => (
                vec![DeviceTypeDescriptor { tree_kind: ModbusTreeKind::ServerDevice, type_name: "com.tridium.modbusCore.server.BModbusServerDevice", display_name: "Modbus Server Device" }],
                vec![DeviceManagerColumn::Name, DeviceManagerColumn::DeviceAddress, DeviceManagerColumn::Status, DeviceManagerColumn::TotalMessages, DeviceManagerColumn::TotalTimeouts],
            ),
        };
        DeviceManagerModel { manager: self, device_types, columns }
    }

    pub const fn device_kind(self) -> ModbusTreeKind {
        match self {
            Self::AsyncSerialClient => ModbusTreeKind::AsyncSerialDevice,
            Self::SerialSlave => ModbusTreeKind::SerialSlaveDevice,
            Self::TcpClient => ModbusTreeKind::TcpDevice,
            Self::TcpGateway => ModbusTreeKind::TcpGatewayDevice,
            Self::TcpSlave => ModbusTreeKind::TcpSlaveDevice,
            Self::Server => ModbusTreeKind::ServerDevice,
        }
    }

    pub const fn default_device_address(self) -> u16 { 1 }

    /// Device address is the Modbus Unit/Slave ID. TCP and serial profiles
    /// retain separate transport configs; the manager never chooses a transport.
    pub fn default_config(self) -> DeviceManagerDefaultConfig {
        match self {
            Self::AsyncSerialClient => DeviceManagerDefaultConfig::AsyncSerial(AsyncSerialDeviceConfig::default()),
            Self::SerialSlave => DeviceManagerDefaultConfig::SerialSlave(SerialSlaveDeviceConfig::default()),
            Self::TcpClient => DeviceManagerDefaultConfig::TcpClient(TcpClientDeviceConfig::default()),
            Self::TcpGateway => DeviceManagerDefaultConfig::TcpGateway(TcpGatewayConfig::default()),
            Self::TcpSlave => DeviceManagerDefaultConfig::TcpSlave(TcpSlaveDeviceConfig::default()),
            Self::Server => DeviceManagerDefaultConfig::Server(ServerDeviceConfig::default()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceManagerDefaultConfig {
    AsyncSerial(AsyncSerialDeviceConfig),
    SerialSlave(SerialSlaveDeviceConfig),
    TcpClient(TcpClientDeviceConfig),
    TcpGateway(TcpGatewayConfig),
    TcpSlave(TcpSlaveDeviceConfig),
    Server(ServerDeviceConfig),
}

/// Niagara Manager promptForNew/newInstance validation, separated from commit.
/// The caller supplies the already-resolved parent component kind and ID.
impl DeviceCreateRequest {
    pub fn plan(&self, manager: DeviceManagerKind) -> Result<DeviceCreatePlan, DeviceManagerError> {
        if self.component_id == 0 || self.parent_id == 0 {
            return Err(DeviceManagerError::ZeroComponentId);
        }
        if self.name.trim().is_empty() {
            return Err(DeviceManagerError::EmptyDeviceName);
        }
        let child = manager.device_kind();
        if !is_legal_parent(child, self.parent_kind) {
            return Err(DeviceManagerError::IllegalParent { child, parent: self.parent_kind });
        }
        if self.device_address > 255 {
            return Err(DeviceManagerError::InvalidUnitId(self.device_address));
        }
        Ok(DeviceCreatePlan {
            manager,
            component_id: self.component_id,
            name: self.name.trim().to_owned(),
            parent_id: self.parent_id,
            device_kind: child,
            device_address: self.device_address,
        })
    }
}

/// Apply a previously validated batch to the canonical Modbus Station tree.
/// The mutation is transactional: build on a clone, and replace the live tree
/// only after every parent, component ID, and parent-child relation is valid.
pub fn commit_device_creation_batch(
    root: &mut crate::tree::ModbusTreeNode,
    plans: &[DeviceCreatePlan],
) -> Result<Vec<u64>, DeviceManagerError> {
    let mut candidate = root.clone();
    let mut created = Vec::with_capacity(plans.len());
    for plan in plans {
        if candidate.find(plan.component_id).is_some() {
            return Err(DeviceManagerError::ExistingComponentId(plan.component_id));
        }
        let parent = candidate.find_mut(plan.parent_id)
            .ok_or(DeviceManagerError::UnknownParent(plan.parent_id))?;
        if !is_legal_parent(plan.device_kind, parent.kind) {
            return Err(DeviceManagerError::IllegalParent { child: plan.device_kind, parent: parent.kind });
        }
        let parent_kind = parent.kind;
        parent.add_child(crate::tree::ModbusTreeNode::new(plan.component_id, plan.device_kind))
            .map_err(|_| DeviceManagerError::IllegalParent { child: plan.device_kind, parent: parent_kind })?;
        created.push(plan.component_id);
    }
    *root = candidate;
    Ok(created)
}

/// Remove devices through the owning Niagara Device Manager only. All targets
/// are validated on a cloned Station tree before any live mutation is applied.
/// A device must have had its Point Manager proxies detached first; this keeps
/// device deletion from silently orphaning Station points or proxy extensions.
pub fn commit_device_removal_batch(
    root: &mut crate::tree::ModbusTreeNode,
    manager: DeviceManagerKind,
    parent_id: u64,
    device_ids: &[u64],
) -> Result<Vec<u64>, DeviceManagerError> {
    let expected = manager.device_kind();
    let mut unique = std::collections::BTreeSet::new();
    let mut candidate = root.clone();
    let parent_children = candidate.find(parent_id)
        .map(|parent| parent.children.iter().map(|child| child.id).collect::<std::collections::BTreeSet<_>>())
        .ok_or(DeviceManagerError::UnknownParent(parent_id))?;

    for &device_id in device_ids {
        if !unique.insert(device_id) {
            return Err(DeviceManagerError::DuplicateDeviceRemoval(device_id));
        }
        let node = candidate.find(device_id)
            .ok_or(DeviceManagerError::UnknownDevice(device_id))?;
        if node.kind != expected {
            return Err(DeviceManagerError::WrongDeviceKind {
                device_id,
                expected,
                actual: node.kind,
            });
        }
        if !parent_children.contains(&device_id) {
            return Err(DeviceManagerError::WrongDeviceParent { device_id, parent_id });
        }
        if !node.children.is_empty() {
            return Err(DeviceManagerError::DeviceHasChildren(device_id));
        }
    }

    for &device_id in device_ids {
        if candidate.remove_descendant(device_id).is_none() {
            return Err(DeviceManagerError::UnknownDevice(device_id));
        }
    }
    *root = candidate;
    Ok(device_ids.to_vec())
}

/// Validate all rows before Station writes any component to its canonical tree.
pub fn plan_device_creation_batch(
    manager: DeviceManagerKind,
    requests: &[DeviceCreateRequest],
) -> Result<Vec<DeviceCreatePlan>, DeviceManagerError> {
    let mut ids = std::collections::BTreeSet::new();
    let mut addresses = std::collections::BTreeSet::new();
    let mut plans = Vec::with_capacity(requests.len());
    for request in requests {
        if !ids.insert(request.component_id) {
            return Err(DeviceManagerError::DuplicateComponentId(request.component_id));
        }
        if !addresses.insert((request.parent_id, request.device_address)) {
            return Err(DeviceManagerError::DuplicateDeviceAddress(request.device_address));
        }
        plans.push(request.plan(manager)?);
    }
    Ok(plans)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: u64, parent_kind: ModbusTreeKind) -> DeviceCreateRequest {
        DeviceCreateRequest {
            component_id: id, name: format!("Device{id}"), parent_kind,
            parent_id: 10, device_address: 1,
        }
    }

    #[test]
    fn manager_models_expose_transport_specific_device_types_and_columns() {
        let tcp = DeviceManagerKind::TcpClient.model();
        assert_eq!(tcp.device_types[0].tree_kind, ModbusTreeKind::TcpDevice);
        assert!(tcp.columns.contains(&DeviceManagerColumn::TotalTransactionIdErrors));
        let serial = DeviceManagerKind::AsyncSerialClient.model();
        assert_eq!(serial.device_types[0].tree_kind, ModbusTreeKind::AsyncSerialDevice);
        assert!(serial.columns.contains(&DeviceManagerColumn::TotalCrcErrors));
    }

    #[test]
    fn manager_creation_enforces_tree_parent_and_unit_id_range() {
        let valid = request(1, ModbusTreeKind::TcpClientNetwork);
        assert_eq!(valid.plan(DeviceManagerKind::TcpClient).unwrap().device_kind, ModbusTreeKind::TcpDevice);
        let invalid_parent = request(2, ModbusTreeKind::ServerNetwork);
        assert!(matches!(invalid_parent.plan(DeviceManagerKind::TcpClient), Err(DeviceManagerError::IllegalParent { .. })));
        let mut invalid_id = request(3, ModbusTreeKind::TcpClientNetwork);
        invalid_id.device_address = 256;
        assert_eq!(invalid_id.plan(DeviceManagerKind::TcpClient), Err(DeviceManagerError::InvalidUnitId(256)));
    }

    #[test]
    fn station_tree_batch_commit_is_atomic_and_checks_existing_ids() {
        let mut root = crate::tree::ModbusTreeNode::new(10, ModbusTreeKind::TcpClientNetwork);
        let good = request(20, ModbusTreeKind::TcpClientNetwork).plan(DeviceManagerKind::TcpClient).unwrap();
        let bad = DeviceCreatePlan { component_id: 21, parent_id: 999, ..good.clone() };
        let before = root.clone();
        assert_eq!(commit_device_creation_batch(&mut root, &[good.clone(), bad]), Err(DeviceManagerError::UnknownParent(999)));
        assert_eq!(root, before, "failed batch must not partially mutate Station tree");
        assert_eq!(commit_device_creation_batch(&mut root, &[good]), Ok(vec![20]));
        assert_eq!(root.find(20).unwrap().kind, ModbusTreeKind::TcpDevice);
    }

    #[test]
    fn device_removal_is_atomic_manager_scoped_and_requires_detached_points() {
        let mut root = crate::tree::ModbusTreeNode::new(10, ModbusTreeKind::TcpClientNetwork);
        let mut device = crate::tree::ModbusTreeNode::new(20, ModbusTreeKind::TcpDevice);
        device.add_child(crate::tree::ModbusTreeNode::new(21, ModbusTreeKind::ClientPointDeviceExt)).unwrap();
        root.add_child(device).unwrap();
        root.add_child(crate::tree::ModbusTreeNode::new(30, ModbusTreeKind::TcpDevice)).unwrap();

        let before = root.clone();
        assert_eq!(
            commit_device_removal_batch(&mut root, DeviceManagerKind::TcpClient, 10, &[20, 30]),
            Err(DeviceManagerError::DeviceHasChildren(20))
        );
        assert_eq!(root, before, "failed deletion must not partially remove another device");

        assert_eq!(
            commit_device_removal_batch(&mut root, DeviceManagerKind::TcpGateway, 10, &[30]),
            Err(DeviceManagerError::WrongDeviceKind {
                device_id: 30,
                expected: ModbusTreeKind::TcpGatewayDevice,
                actual: ModbusTreeKind::TcpDevice,
            })
        );
        assert_eq!(commit_device_removal_batch(&mut root, DeviceManagerKind::TcpClient, 10, &[30]), Ok(vec![30]));
        assert!(root.find(30).is_none());
        assert!(root.find(20).is_some());
    }

    #[test]
    fn device_manager_cannot_remove_same_kind_device_from_another_network() {
        let mut first_network = crate::tree::ModbusTreeNode::new(10, ModbusTreeKind::TcpClientNetwork);
        first_network.add_child(crate::tree::ModbusTreeNode::new(20, ModbusTreeKind::TcpDevice)).unwrap();
        let second_network = crate::tree::ModbusTreeNode::new(11, ModbusTreeKind::TcpClientNetwork);
        let mut root = crate::tree::ModbusTreeNode {
            id: 1,
            kind: ModbusTreeKind::ClientNetwork,
            children: vec![first_network, second_network],
        };
        let before = root.clone();

        assert_eq!(
            commit_device_removal_batch(&mut root, DeviceManagerKind::TcpClient, 11, &[20]),
            Err(DeviceManagerError::WrongDeviceParent { device_id: 20, parent_id: 11 })
        );
        assert_eq!(root, before, "Device Manager removal must stay inside its selected network");
    }

    #[test]
    fn device_removal_rejects_unknown_and_duplicate_ids() {
        let mut root = crate::tree::ModbusTreeNode::new(10, ModbusTreeKind::TcpClientNetwork);
        root.add_child(crate::tree::ModbusTreeNode::new(20, ModbusTreeKind::TcpDevice)).unwrap();
        assert_eq!(
            commit_device_removal_batch(&mut root, DeviceManagerKind::TcpClient, 10, &[20, 20]),
            Err(DeviceManagerError::DuplicateDeviceRemoval(20))
        );
        assert_eq!(
            commit_device_removal_batch(&mut root, DeviceManagerKind::TcpClient, 10, &[99]),
            Err(DeviceManagerError::UnknownDevice(99))
        );
    }

    #[test]
    fn manager_batch_rejects_duplicate_ids_and_unit_addresses_before_commit() {
        let first = request(1, ModbusTreeKind::TcpClientNetwork);
        let mut duplicate_id = first.clone();
        duplicate_id.device_address = 2;
        assert_eq!(plan_device_creation_batch(DeviceManagerKind::TcpClient, &[first.clone(), duplicate_id]), Err(DeviceManagerError::DuplicateComponentId(1)));
        let mut duplicate_address = request(2, ModbusTreeKind::TcpClientNetwork);
        duplicate_address.component_id = 2;
        assert_eq!(plan_device_creation_batch(DeviceManagerKind::TcpClient, &[first, duplicate_address]), Err(DeviceManagerError::DuplicateDeviceAddress(1)));
    }
}

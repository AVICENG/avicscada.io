//! Niagara Modbus driver tree contracts (device folders and point folders).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModbusTreeKind {
    AsyncSerialNetwork,
    AsyncSerialDeviceFolder,
    AsyncSerialDevice,
    SerialSlaveNetwork,
    SerialSlaveDeviceFolder,
    SerialSlaveDevice,
    ClientNetwork,
    ClientDeviceFolder,
    ClientDevice,
    TcpClientNetwork,
    TcpDeviceFolder,
    TcpDevice,
    TcpGateway,
    TcpGatewayDeviceFolder,
    TcpGatewayDevice,
    TcpSlaveNetwork,
    TcpSlaveDeviceFolder,
    TcpSlaveDevice,
    ClientPointDeviceExt,
    ClientPointFolder,
    ClientProxy,
    ServerNetwork,
    ServerDeviceFolder,
    ServerDevice,
    ServerPointDeviceExt,
    ServerPointFolder,
    ServerProxy,
}

pub fn is_legal_parent(child: ModbusTreeKind, parent: ModbusTreeKind) -> bool {
    use ModbusTreeKind::*;
    match child {
        AsyncSerialDeviceFolder => matches!(parent, AsyncSerialNetwork | AsyncSerialDeviceFolder),
        AsyncSerialDevice => matches!(parent, AsyncSerialNetwork | AsyncSerialDeviceFolder),
        SerialSlaveDeviceFolder => matches!(parent, SerialSlaveNetwork | SerialSlaveDeviceFolder),
        SerialSlaveDevice => matches!(parent, SerialSlaveNetwork | SerialSlaveDeviceFolder),
        ClientDeviceFolder => matches!(parent, ClientNetwork | ClientDeviceFolder),
        ClientDevice => matches!(parent, ClientNetwork | ClientDeviceFolder),
        TcpGateway => matches!(parent, TcpClientNetwork | TcpDeviceFolder),
        TcpDeviceFolder => matches!(parent, TcpClientNetwork | TcpGateway | TcpDeviceFolder),
        TcpDevice => matches!(parent, TcpClientNetwork | TcpDeviceFolder),
        TcpGatewayDeviceFolder => matches!(parent, TcpGateway | TcpGatewayDeviceFolder),
        TcpGatewayDevice => matches!(parent, TcpGateway | TcpGatewayDeviceFolder),
        TcpSlaveDeviceFolder => matches!(parent, TcpSlaveNetwork | TcpSlaveDeviceFolder),
        TcpSlaveDevice => matches!(parent, TcpSlaveNetwork | TcpSlaveDeviceFolder),
        ClientPointDeviceExt => matches!(parent, ClientDevice | AsyncSerialDevice | TcpDevice | TcpGatewayDevice),
        ClientPointFolder => matches!(parent, ClientPointDeviceExt | ClientPointFolder),
        ClientProxy => matches!(parent, ClientPointDeviceExt | ClientPointFolder),
        ServerDeviceFolder => matches!(parent, ServerNetwork | ServerDeviceFolder),
        ServerDevice => matches!(parent, ServerNetwork | ServerDeviceFolder),
        ServerPointDeviceExt => matches!(parent, ServerDevice | SerialSlaveDevice | TcpSlaveDevice),
        ServerPointFolder => matches!(parent, ServerPointDeviceExt | ServerPointFolder),
        ServerProxy => matches!(parent, ServerPointDeviceExt | ServerPointFolder),
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModbusTreeError {
    IllegalParent { child: ModbusTreeKind, parent: ModbusTreeKind },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModbusTreeNode {
    pub id: u64,
    pub kind: ModbusTreeKind,
    pub children: Vec<ModbusTreeNode>,
}

impl ModbusTreeNode {
    pub fn new(id: u64, kind: ModbusTreeKind) -> Self {
        Self { id, kind, children: Vec::new() }
    }

    pub fn add_child(&mut self, child: ModbusTreeNode) -> Result<(), ModbusTreeError> {
        if !is_legal_parent(child.kind, self.kind) {
            return Err(ModbusTreeError::IllegalParent { child: child.kind, parent: self.kind });
        }
        self.children.push(child);
        Ok(())
    }

    pub fn find(&self, id: u64) -> Option<&ModbusTreeNode> {
        if self.id == id { return Some(self); }
        self.children.iter().find_map(|child| child.find(id))
    }

    pub fn find_mut(&mut self, id: u64) -> Option<&mut ModbusTreeNode> {
        if self.id == id { return Some(self); }
        self.children.iter_mut().find_map(|child| child.find_mut(id))
    }

    /// Remove a descendant without ever allowing the Station root to be removed.
    /// The caller must validate ownership and emptiness before invoking this mutation.
    pub fn remove_descendant(&mut self, id: u64) -> Option<ModbusTreeNode> {
        if let Some(index) = self.children.iter().position(|child| child.id == id) {
            return Some(self.children.remove(index));
        }
        self.children.iter_mut().find_map(|child| child.remove_descendant(id))
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descendant_removal_preserves_root_and_unrelated_branches() {
        let mut root = ModbusTreeNode::new(1, ModbusTreeKind::TcpClientNetwork);
        let mut folder = ModbusTreeNode::new(2, ModbusTreeKind::TcpDeviceFolder);
        folder.add_child(ModbusTreeNode::new(3, ModbusTreeKind::TcpDevice)).unwrap();
        root.add_child(folder).unwrap();
        root.add_child(ModbusTreeNode::new(4, ModbusTreeKind::TcpDevice)).unwrap();

        assert_eq!(root.remove_descendant(3).unwrap().id, 3);
        assert!(root.find(3).is_none());
        assert!(root.find(4).is_some());
        assert!(root.remove_descendant(1).is_none(), "root is never removable");
    }
}

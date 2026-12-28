//! Niagara modbusCore-wb BModbusPointManager behavior, expressed as Station-owned Rust contracts.
//!
//! This module is the protocol-side engineering model behind the HTML5 Point
//! Manager. It validates a complete create operation before the Station tree
//! is mutated; it does not create synthetic point IDs or write directly to a
//! transport session.

use crate::address::FlexAddress;
use crate::enums::{AddressFormat, DataType, RegisterKind, ReplaceExistingMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointManagerKind {
    Client,
    Server,
}

/// Niagara BModbusPointManager table columns, kept in source order.
/// Client and server managers intentionally expose different schemas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointManagerColumn {
    Path, Name, Type, Value, Enabled, Tuning, AbsoluteAddress, FaultCause,
    PollFrequency, DataAddress, RegisterType, DataType, StatusType, BitNumber,
    BeginningBit, NumberOfBits, DataSource, NumberOfRegisters, DeviceFacets,
    PointFacets, Conversion, DeviceValue, ExecutionResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointManagerModel {
    pub manager: PointManagerKind,
    pub columns: Vec<PointManagerColumn>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddPointDefaults {
    pub count: u16,
    pub address_format: AddressFormat,
    pub data_type: DataType,
}

impl Default for AddPointDefaults {
    /// BModbusPointManager Add Point dialog bytecode defaults.
    fn default() -> Self {
        Self { count: 1, address_format: AddressFormat::Modbus, data_type: DataType::Integer }
    }
}

impl PointManagerKind {
    /// Exact client/slave column sets built by Niagara's Workbench model.
    pub fn model(self) -> PointManagerModel {
        use PointManagerColumn::*;
        let columns = match self {
            Self::Client => vec![
                Path, Name, Type, Value, Enabled, Tuning, AbsoluteAddress,
                FaultCause, PollFrequency, DataAddress, RegisterType, DataType,
                StatusType, BitNumber, BeginningBit, NumberOfBits, DataSource,
                NumberOfRegisters, DeviceFacets, PointFacets, Conversion,
                DeviceValue, ExecutionResult,
            ],
            Self::Server => vec![
                Path, Name, Type, Value, Enabled, Tuning, PollFrequency,
                DataAddress, FaultCause, RegisterType, DataType, StatusType,
                BitNumber, BeginningBit, NumberOfBits, DeviceFacets, PointFacets,
                Conversion, DeviceValue, ExecutionResult,
            ],
        };
        PointManagerModel { manager: self, columns }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedPointKind {
    Boolean,
    Numeric,
    EnumBits,
    NumericBits,
    RegisterBit,
    String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointCreateRequest {
    pub station_point_id: u64,
    pub proxy_id: u64,
    pub kind: ManagedPointKind,
    pub address: FlexAddress,
    pub register_kind: RegisterKind,
    pub data_type: DataType,
    pub bit_offset: Option<u8>,
    pub number_registers: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointCreatePlan {
    pub manager: PointManagerKind,
    pub station_point_id: u64,
    pub proxy_id: u64,
    pub kind: ManagedPointKind,
    pub address: FlexAddress,
    pub register_kind: RegisterKind,
    pub function_code: u8,
    pub data_type: DataType,
    pub register_span: u16,
    pub bit_offset: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointManagerError {
    ZeroStationPointId,
    ZeroProxyId,
    DuplicateStationPointId(u64),
    DuplicateProxyId(u64),
    InvalidAddress,
    AddressRegisterMismatch,
    PointRegisterMismatch(ManagedPointKind),
    BitOffsetRequired,
    BitOffsetOutOfRange(u8),
    UnexpectedBitOffset,
    StringRegisterCountRequired,
    StringRegisterCountOutOfRange(u16),
    UnexpectedStringRegisterCount,
    NumericTypeNotSupported(DataType),
    UnsupportedPointKindForManager(ManagedPointKind),
    UnknownParent(u64),
    ExistingProxyId(u64),
    UnknownProxyForRemoval(u64),
    WrongProxyKind { proxy_id: u64, expected: crate::tree::ModbusTreeKind, actual: crate::tree::ModbusTreeKind },
    DuplicateProxyRemoval(u64),
    IllegalTreeParent { child: crate::tree::ModbusTreeKind, parent: crate::tree::ModbusTreeKind },
    WrongProxyParent { proxy_id: u64, parent_id: u64 },
}

impl PointCreateRequest {
    pub fn plan(&self, manager: PointManagerKind) -> Result<PointCreatePlan, PointManagerError> {
        if self.station_point_id == 0 {
            return Err(PointManagerError::ZeroStationPointId);
        }
        if self.proxy_id == 0 {
            return Err(PointManagerError::ZeroProxyId);
        }
        if !self.address.is_valid() {
            return Err(PointManagerError::InvalidAddress);
        }

        if self.address.format() == AddressFormat::Modbus {
            let address_kind = if self.address.is_modbus_holding_address() {
                Some(RegisterKind::HoldingRegister)
            } else if self.address.is_modbus_input_address() {
                Some(RegisterKind::InputRegister)
            } else if self.address.is_modbus_coil_address() {
                Some(RegisterKind::DiscreteCoil)
            } else if self.address.is_modbus_status_address() {
                Some(RegisterKind::DiscreteInput)
            } else {
                None
            };
            if address_kind != Some(self.register_kind) {
                return Err(PointManagerError::AddressRegisterMismatch);
            }
        }

        if manager == PointManagerKind::Server && matches!(self.kind, ManagedPointKind::EnumBits | ManagedPointKind::NumericBits | ManagedPointKind::String) {
            return Err(PointManagerError::UnsupportedPointKindForManager(self.kind));
        }

        let register_span = match self.kind {
            ManagedPointKind::Boolean => {
                if !self.register_kind.is_bit_access() {
                    return Err(PointManagerError::PointRegisterMismatch(self.kind));
                }
                if self.bit_offset.is_some() || self.number_registers.is_some() {
                    return Err(if self.bit_offset.is_some() {
                        PointManagerError::UnexpectedBitOffset
                    } else {
                        PointManagerError::UnexpectedStringRegisterCount
                    });
                }
                1
            }
            ManagedPointKind::Numeric | ManagedPointKind::NumericBits | ManagedPointKind::EnumBits => {
                if self.register_kind.is_bit_access() {
                    return Err(PointManagerError::PointRegisterMismatch(self.kind));
                }
                if self.bit_offset.is_some() || self.number_registers.is_some() {
                    return Err(if self.bit_offset.is_some() {
                        PointManagerError::UnexpectedBitOffset
                    } else {
                        PointManagerError::UnexpectedStringRegisterCount
                    });
                }
                match self.data_type {
                    DataType::Long | DataType::Float => 2,
                    DataType::Integer | DataType::SignedInteger | DataType::UnsignedLong => 1,
                }
            }
            ManagedPointKind::RegisterBit => {
                if self.register_kind.is_bit_access() {
                    return Err(PointManagerError::PointRegisterMismatch(self.kind));
                }
                let offset = self.bit_offset.ok_or(PointManagerError::BitOffsetRequired)?;
                if offset > 15 {
                    return Err(PointManagerError::BitOffsetOutOfRange(offset));
                }
                if self.number_registers.is_some() {
                    return Err(PointManagerError::UnexpectedStringRegisterCount);
                }
                1
            }
            ManagedPointKind::String => {
                if self.register_kind.is_bit_access() {
                    return Err(PointManagerError::PointRegisterMismatch(self.kind));
                }
                if self.bit_offset.is_some() {
                    return Err(PointManagerError::UnexpectedBitOffset);
                }
                let count = self.number_registers.ok_or(PointManagerError::StringRegisterCountRequired)?;
                if !(1..=125).contains(&count) {
                    return Err(PointManagerError::StringRegisterCountOutOfRange(count));
                }
                count
            }
        };

        Ok(PointCreatePlan {
            manager,
            station_point_id: self.station_point_id,
            proxy_id: self.proxy_id,
            kind: self.kind,
            address: self.address.clone(),
            register_kind: self.register_kind,
            function_code: self.register_kind.function_code(),
            data_type: self.data_type,
            register_span,
            bit_offset: self.bit_offset,
        })
    }
}

/// Fully validated Niagara Point Manager Learn/Import operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointLearnPlan {
    pub manager: PointManagerKind,
    pub parent_id: u64,
    pub replace_mode: ReplaceExistingMode,
    pub remove_proxy_ids: Vec<u64>,
    pub create_points: Vec<PointCreatePlan>,
}

/// Build a Learn plan from the discovered device rows. Discovery itself is
/// transport-specific; this function applies Niagara Replace Existing vs
/// Append semantics before any Station tree mutation occurs.
pub fn plan_point_learn(
    manager: PointManagerKind,
    parent_id: u64,
    requests: &[PointCreateRequest],
    existing_proxy_ids: &[u64],
    replace_mode: ReplaceExistingMode,
) -> Result<PointLearnPlan, PointManagerError> {
    if parent_id == 0 {
        return Err(PointManagerError::UnknownParent(parent_id));
    }
    let mut existing = std::collections::BTreeSet::new();
    for id in existing_proxy_ids {
        if *id == 0 || !existing.insert(*id) {
            return Err(PointManagerError::DuplicateProxyRemoval(*id));
        }
    }
    let create_points = plan_point_creation_batch(manager, requests)?;
    if replace_mode == ReplaceExistingMode::AppendToExistingEntries {
        for point in &create_points {
            if existing.contains(&point.proxy_id) {
                return Err(PointManagerError::ExistingProxyId(point.proxy_id));
            }
        }
    }
    Ok(PointLearnPlan {
        manager,
        parent_id,
        replace_mode,
        remove_proxy_ids: if replace_mode == ReplaceExistingMode::ReplaceExistingEntries {
            existing_proxy_ids.to_vec()
        } else {
            Vec::new()
        },
        create_points,
    })
}

/// Commit replacement/removal and learned proxy creation as one atomic tree
/// transaction. A failed removal, ownership check, parent check or create
/// validation leaves the original Station tree byte-for-byte unchanged.
pub fn commit_point_learn(
    root: &mut crate::tree::ModbusTreeNode,
    plan: &PointLearnPlan,
) -> Result<Vec<u64>, PointManagerError> {
    let mut candidate = root.clone();
    if !plan.remove_proxy_ids.is_empty() {
        let parent = candidate.find(plan.parent_id)
            .ok_or(PointManagerError::UnknownParent(plan.parent_id))?;
        for proxy_id in &plan.remove_proxy_ids {
            if !parent.children.iter().any(|child| child.id == *proxy_id) {
                return Err(PointManagerError::WrongProxyParent {
                    proxy_id: *proxy_id,
                    parent_id: plan.parent_id,
                });
            }
        }
        commit_point_removal_batch(
            &mut candidate,
            plan.manager,
            &plan.remove_proxy_ids,
        )?;
    }
    let created = commit_point_creation_batch(
        &mut candidate,
        plan.parent_id,
        plan.manager,
        &plan.create_points,
    )?;
    *root = candidate;
    Ok(created)
}

/// Commit proxy nodes into the canonical Station tree as one transaction.
/// Point identities remain owned by Station; this operation only installs the
/// protocol ProxyExt nodes after their point plans have passed validation.
pub fn commit_point_creation_batch(
    root: &mut crate::tree::ModbusTreeNode,
    parent_id: u64,
    manager: PointManagerKind,
    plans: &[PointCreatePlan],
) -> Result<Vec<u64>, PointManagerError> {
    let mut candidate = root.clone();
    let mut created = Vec::with_capacity(plans.len());
    let proxy_kind = match manager {
        PointManagerKind::Client => crate::tree::ModbusTreeKind::ClientProxy,
        PointManagerKind::Server => crate::tree::ModbusTreeKind::ServerProxy,
    };
    for plan in plans {
        if plan.manager != manager {
            return Err(PointManagerError::UnsupportedPointKindForManager(plan.kind));
        }
        if candidate.find(plan.proxy_id).is_some() {
            return Err(PointManagerError::ExistingProxyId(plan.proxy_id));
        }
        let parent = candidate.find_mut(parent_id)
            .ok_or(PointManagerError::UnknownParent(parent_id))?;
        let parent_kind = parent.kind;
        if !crate::tree::is_legal_parent(proxy_kind, parent_kind) {
            return Err(PointManagerError::IllegalTreeParent { child: proxy_kind, parent: parent_kind });
        }
        parent.add_child(crate::tree::ModbusTreeNode::new(plan.proxy_id, proxy_kind))
            .map_err(|_| PointManagerError::IllegalTreeParent { child: proxy_kind, parent: parent_kind })?;
        created.push(plan.proxy_id);
    }
    *root = candidate;
    Ok(created)
}

/// Remove a batch of Niagara ProxyExt nodes as one Station-tree transaction.
/// Only the selected manager's proxy kind can be removed; the Station point,
/// device, network and folder identities are never deleted by this operation.
pub fn commit_point_removal_batch(
    root: &mut crate::tree::ModbusTreeNode,
    manager: PointManagerKind,
    proxy_ids: &[u64],
) -> Result<Vec<u64>, PointManagerError> {
    let expected = match manager {
        PointManagerKind::Client => crate::tree::ModbusTreeKind::ClientProxy,
        PointManagerKind::Server => crate::tree::ModbusTreeKind::ServerProxy,
    };
    let mut seen = std::collections::BTreeSet::new();
    for id in proxy_ids {
        if !seen.insert(*id) {
            return Err(PointManagerError::DuplicateProxyRemoval(*id));
        }
        let node = root.find(*id).ok_or(PointManagerError::UnknownProxyForRemoval(*id))?;
        if node.kind != expected {
            return Err(PointManagerError::WrongProxyKind {
                proxy_id: *id, expected, actual: node.kind,
            });
        }
    }

    // Validate all identities before touching the original tree.
    let mut candidate = root.clone();
    for id in proxy_ids {
        if candidate.remove_descendant(*id).is_none() {
            return Err(PointManagerError::UnknownProxyForRemoval(*id));
        }
    }
    *root = candidate;
    Ok(proxy_ids.to_vec())
}

/// Validate the complete Manager selection before the caller commits any tree
/// mutation. Niagara's Manager creates rows as a batch; partial creation on a
/// late validation error is deliberately prevented at the Station boundary.
pub fn plan_point_creation_batch(
    manager: PointManagerKind,
    requests: &[PointCreateRequest],
) -> Result<Vec<PointCreatePlan>, PointManagerError> {
    let mut point_ids = std::collections::BTreeSet::new();
    let mut proxy_ids = std::collections::BTreeSet::new();
    let mut plans = Vec::with_capacity(requests.len());
    for request in requests {
        if !point_ids.insert(request.station_point_id) {
            return Err(PointManagerError::DuplicateStationPointId(request.station_point_id));
        }
        if !proxy_ids.insert(request.proxy_id) {
            return Err(PointManagerError::DuplicateProxyId(request.proxy_id));
        }
        plans.push(request.plan(manager)?);
    }
    Ok(plans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enums::AddressFormat;

    #[test]
    fn niagara_point_manager_models_preserve_distinct_ordered_column_sets() {
        let client = PointManagerKind::Client.model();
        let server = PointManagerKind::Server.model();
        assert_eq!(client.columns.len(), 23);
        assert_eq!(server.columns.len(), 20);
        assert_eq!(client.columns[6], PointManagerColumn::AbsoluteAddress);
        assert_eq!(client.columns[16], PointManagerColumn::DataSource);
        assert_eq!(client.columns[17], PointManagerColumn::NumberOfRegisters);
        assert_eq!(server.columns[6], PointManagerColumn::PollFrequency);
        assert_eq!(server.columns[7], PointManagerColumn::DataAddress);
        assert!(!server.columns.contains(&PointManagerColumn::AbsoluteAddress));
        assert!(!server.columns.contains(&PointManagerColumn::DataSource));
        assert!(!server.columns.contains(&PointManagerColumn::NumberOfRegisters));
    }

    #[test]
    fn niagara_add_point_dialog_defaults_are_preserved() {
        assert_eq!(AddPointDefaults::default(), AddPointDefaults {
            count: 1,
            address_format: AddressFormat::Modbus,
            data_type: DataType::Integer,
        });
    }

    fn request(kind: ManagedPointKind, address: &str, register_kind: RegisterKind) -> PointCreateRequest {
        PointCreateRequest {
            station_point_id: 1,
            proxy_id: 11,
            kind,
            address: FlexAddress::new(AddressFormat::Modbus, address),
            register_kind,
            data_type: DataType::Integer,
            bit_offset: None,
            number_registers: None,
        }
    }

    #[test]
    fn point_manager_builds_typed_numeric_and_string_spans() {
        let mut numeric = request(ManagedPointKind::Numeric, "40001", RegisterKind::HoldingRegister);
        numeric.data_type = DataType::Float;
        assert_eq!(numeric.plan(PointManagerKind::Client).unwrap().register_span, 2);

        let mut string = request(ManagedPointKind::String, "40010", RegisterKind::HoldingRegister);
        string.number_registers = Some(12);
        assert_eq!(string.plan(PointManagerKind::Client).unwrap().register_span, 12);
    }

    #[test]
    fn point_manager_rejects_register_family_mismatch_and_bad_bit_offset() {
        let bad = request(ManagedPointKind::Numeric, "00001", RegisterKind::HoldingRegister);
        assert_eq!(bad.plan(PointManagerKind::Client), Err(PointManagerError::AddressRegisterMismatch));

        let mut bit = request(ManagedPointKind::RegisterBit, "40001", RegisterKind::HoldingRegister);
        bit.bit_offset = Some(16);
        assert_eq!(bit.plan(PointManagerKind::Client), Err(PointManagerError::BitOffsetOutOfRange(16)));
    }

    #[test]
    fn proxy_tree_batch_commit_is_atomic_and_preserves_station_point_ownership() {
        let mut root = crate::tree::ModbusTreeNode::new(10, crate::tree::ModbusTreeKind::ClientPointDeviceExt);
        let mut point = request(ManagedPointKind::Boolean, "00001", RegisterKind::DiscreteCoil);
        point.station_point_id = 99;
        let plan = point.plan(PointManagerKind::Client).unwrap();
        assert_eq!(commit_point_creation_batch(&mut root, 10, PointManagerKind::Client, std::slice::from_ref(&plan)), Ok(vec![11]));
        assert_eq!(root.find(11).unwrap().kind, crate::tree::ModbusTreeKind::ClientProxy);
        assert!(root.find(99).is_none(), "proxy manager must not invent or insert Station point identity");
        assert_eq!(commit_point_creation_batch(&mut root, 10, PointManagerKind::Client, &[plan]), Err(PointManagerError::ExistingProxyId(11)));
    }

    #[test]
    fn proxy_removal_batch_is_atomic_and_preserves_station_ancestors() {
        let mut root = crate::tree::ModbusTreeNode::new(1, crate::tree::ModbusTreeKind::ClientNetwork);
        let mut device = crate::tree::ModbusTreeNode::new(2, crate::tree::ModbusTreeKind::ClientDevice);
        let mut ext = crate::tree::ModbusTreeNode::new(3, crate::tree::ModbusTreeKind::ClientPointDeviceExt);
        ext.add_child(crate::tree::ModbusTreeNode::new(4, crate::tree::ModbusTreeKind::ClientProxy)).unwrap();
        ext.add_child(crate::tree::ModbusTreeNode::new(5, crate::tree::ModbusTreeKind::ClientProxy)).unwrap();
        device.add_child(ext).unwrap();
        root.add_child(device).unwrap();

        assert_eq!(
            commit_point_removal_batch(&mut root, PointManagerKind::Client, &[4, 99]),
            Err(PointManagerError::UnknownProxyForRemoval(99))
        );
        assert!(root.find(4).is_some(), "failed batch must not partially delete");
        assert_eq!(
            commit_point_removal_batch(&mut root, PointManagerKind::Client, &[4, 5]),
            Ok(vec![4, 5])
        );
        assert!(root.find(4).is_none() && root.find(5).is_none());
        assert!(root.find(1).is_some() && root.find(2).is_some() && root.find(3).is_some());
    }

    #[test]
    fn proxy_removal_rejects_wrong_manager_and_duplicate_ids() {
        let mut root = crate::tree::ModbusTreeNode::new(10, crate::tree::ModbusTreeKind::ServerPointDeviceExt);
        root.add_child(crate::tree::ModbusTreeNode::new(11, crate::tree::ModbusTreeKind::ServerProxy)).unwrap();
        assert!(matches!(
            commit_point_removal_batch(&mut root, PointManagerKind::Client, &[11]),
            Err(PointManagerError::WrongProxyKind { proxy_id: 11, .. })
        ));
        assert_eq!(
            commit_point_removal_batch(&mut root, PointManagerKind::Server, &[11, 11]),
            Err(PointManagerError::DuplicateProxyRemoval(11))
        );
        assert!(root.find(11).is_some());
    }

    #[test]
    fn niagara_learn_replace_commits_delete_and_create_atomically() {
        let mut root = crate::tree::ModbusTreeNode::new(1, crate::tree::ModbusTreeKind::ClientPointDeviceExt);
        root.add_child(crate::tree::ModbusTreeNode::new(20, crate::tree::ModbusTreeKind::ClientProxy)).unwrap();
        let mut learned = request(ManagedPointKind::Boolean, "00002", RegisterKind::DiscreteCoil);
        learned.proxy_id = 21;
        let plan = plan_point_learn(
            PointManagerKind::Client, 1, &[learned], &[20],
            ReplaceExistingMode::ReplaceExistingEntries,
        ).unwrap();
        assert_eq!(plan.remove_proxy_ids, vec![20]);
        assert_eq!(commit_point_learn(&mut root, &plan), Ok(vec![21]));
        assert!(root.find(20).is_none());
        assert!(root.find(21).is_some());
    }

    #[test]
    fn niagara_learn_replace_cannot_delete_proxy_from_another_device() {
        let mut root = crate::tree::ModbusTreeNode::new(1, crate::tree::ModbusTreeKind::ClientNetwork);
        let mut first_device = crate::tree::ModbusTreeNode::new(2, crate::tree::ModbusTreeKind::ClientDevice);
        let mut first_ext = crate::tree::ModbusTreeNode::new(3, crate::tree::ModbusTreeKind::ClientPointDeviceExt);
        first_ext.add_child(crate::tree::ModbusTreeNode::new(20, crate::tree::ModbusTreeKind::ClientProxy)).unwrap();
        first_device.add_child(first_ext).unwrap();
        let mut second_device = crate::tree::ModbusTreeNode::new(4, crate::tree::ModbusTreeKind::ClientDevice);
        let second_ext = crate::tree::ModbusTreeNode::new(5, crate::tree::ModbusTreeKind::ClientPointDeviceExt);
        second_device.add_child(second_ext).unwrap();
        root.add_child(first_device).unwrap();
        root.add_child(second_device).unwrap();

        let mut learned = request(ManagedPointKind::Boolean, "00002", RegisterKind::DiscreteCoil);
        learned.proxy_id = 21;
        let plan = PointLearnPlan {
            manager: PointManagerKind::Client,
            parent_id: 5,
            replace_mode: ReplaceExistingMode::ReplaceExistingEntries,
            remove_proxy_ids: vec![20],
            create_points: vec![learned.plan(PointManagerKind::Client).unwrap()],
        };
        let before = root.clone();
        assert_eq!(
            commit_point_learn(&mut root, &plan),
            Err(PointManagerError::WrongProxyParent { proxy_id: 20, parent_id: 5 })
        );
        assert_eq!(root, before, "a Replace Existing operation must never remove another device's proxy");
    }

    #[test]
    fn niagara_learn_append_preserves_existing_and_rejects_collision() {
        let mut root = crate::tree::ModbusTreeNode::new(1, crate::tree::ModbusTreeKind::ClientPointDeviceExt);
        root.add_child(crate::tree::ModbusTreeNode::new(20, crate::tree::ModbusTreeKind::ClientProxy)).unwrap();
        let mut learned = request(ManagedPointKind::Boolean, "00002", RegisterKind::DiscreteCoil);
        learned.proxy_id = 21;
        let plan = plan_point_learn(
            PointManagerKind::Client, 1, &[learned.clone()], &[20],
            ReplaceExistingMode::AppendToExistingEntries,
        ).unwrap();
        assert!(plan.remove_proxy_ids.is_empty());
        assert_eq!(commit_point_learn(&mut root, &plan), Ok(vec![21]));
        assert!(root.find(20).is_some() && root.find(21).is_some());

        learned.proxy_id = 20;
        assert_eq!(
            plan_point_learn(
                PointManagerKind::Client, 1, &[learned], &[20],
                ReplaceExistingMode::AppendToExistingEntries,
            ),
            Err(PointManagerError::ExistingProxyId(20))
        );
    }

    #[test]
    fn niagara_learn_failed_replace_leaves_tree_unchanged() {
        let mut root = crate::tree::ModbusTreeNode::new(1, crate::tree::ModbusTreeKind::ClientPointDeviceExt);
        root.add_child(crate::tree::ModbusTreeNode::new(20, crate::tree::ModbusTreeKind::ServerProxy)).unwrap();
        let mut learned = request(ManagedPointKind::Boolean, "00002", RegisterKind::DiscreteCoil);
        learned.proxy_id = 21;
        let plan = PointLearnPlan {
            manager: PointManagerKind::Client,
            parent_id: 1,
            replace_mode: ReplaceExistingMode::ReplaceExistingEntries,
            remove_proxy_ids: vec![20],
            create_points: vec![learned.plan(PointManagerKind::Client).unwrap()],
        };
        assert!(matches!(
            commit_point_learn(&mut root, &plan),
            Err(PointManagerError::WrongProxyKind { proxy_id: 20, .. })
        ));
        assert!(root.find(20).is_some());
        assert!(root.find(21).is_none());
    }

    #[test]
    fn point_manager_batch_is_atomic_and_rejects_duplicate_station_ids() {
        let first = request(ManagedPointKind::Boolean, "00001", RegisterKind::DiscreteCoil);
        let mut second = first.clone();
        second.proxy_id = 12;
        assert_eq!(
            plan_point_creation_batch(PointManagerKind::Client, &[first, second]),
            Err(PointManagerError::DuplicateStationPointId(1))
        );
    }
}

//! Niagara Modbus Device Manager discovery job state and result model.
//!
//! Transport-specific probes are issued by the TCP/serial Host. This module
//! owns the Station-side job lifecycle, validation, de-duplication and paging;
//! it deliberately does not invent a probe function or own a socket/COM port.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryPhase {
    Queued,
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryRequest {
    pub first_unit_id: u8,
    pub last_unit_id: u8,
    pub page_size: usize,
}

/// Explicit, operator-selected read probe used by the Host during Learn.
/// No undocumented register address is guessed: the caller supplies the
/// function/address/quantity and a stable strategy ID from Station config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryProbeStrategy {
    pub probe_id: String,
    pub function_code: u8,
    pub start_address: u16,
    pub quantity: u16,
}

impl DiscoveryProbeStrategy {
    pub fn validate(&self) -> Result<(), DiscoveryError> {
        let maximum = match self.function_code {
            1 | 2 => 2_000,
            3 | 4 => 125,
            _ => 0,
        };
        if self.probe_id.trim().is_empty() || maximum == 0
            || self.quantity == 0 || self.quantity > maximum
            || u32::from(self.start_address) + u32::from(self.quantity) > 65_536
        {
            return Err(DiscoveryError::InvalidProbeStrategy {
                function_code: self.function_code,
                quantity: self.quantity,
            });
        }
        Ok(())
    }

    pub fn request(&self, unit_id: u8) -> Result<crate::protocol::ReadRequest, DiscoveryError> {
        self.validate()?;
        if !(1..=247).contains(&unit_id) {
            return Err(DiscoveryError::UnitIdOutOfRange(unit_id));
        }
        Ok(crate::protocol::ReadRequest::new(
            unit_id, self.function_code, self.start_address, self.quantity,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryObservation {
    pub unit_id: u8,
    /// Stable identifier for the probe strategy selected by the Host.
    pub probe_id: String,
    /// Exact response bytes retained for later Niagara-compatible interpretation.
    pub response: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDevice {
    pub unit_id: u8,
    pub observations: Vec<DiscoveryObservation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryPage {
    pub items: Vec<DiscoveredDevice>,
    pub next_offset: Option<usize>,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryError {
    InvalidUnitRange { first: u8, last: u8 },
    InvalidPageSize,
    InvalidPhase(DiscoveryPhase),
    UnitIdOutOfRange(u8),
    UnitIdOutsideRequestedRange(u8),
    EmptyProbeId,
    ConflictingObservation { unit_id: u8, probe_id: String },
    EmptyFailureReason,
    InvalidProbeStrategy { function_code: u8, quantity: u16 },
    UnexpectedProbeResponse { function_code: u8 },
    ProbeAlreadyInFlight(u8),
    NoProbeInFlight,
    ProbeResultUnitMismatch { expected: u8, actual: u8 },
    IncompleteScan { next_unit_id: Option<u8>, in_flight: Option<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryJob {
    request: DiscoveryRequest,
    phase: DiscoveryPhase,
    devices: BTreeMap<u8, Vec<DiscoveryObservation>>,
    failure: Option<String>,
    next_probe_unit_id: Option<u8>,
    in_flight_unit_id: Option<u8>,
    attempted_count: usize,
    responsive_count: usize,
}

/// Convert a Learn/Discover result page into Niagara Device Manager creation
/// plans. Component identity/name allocation stays with Station, while the
/// discovered Unit ID becomes the device address and manager validation remains
/// the single authority for legal network/device relationships.
pub fn plan_discovered_device_import(
    manager: crate::device_manager::DeviceManagerKind,
    parent_kind: crate::tree::ModbusTreeKind,
    parent_id: u64,
    devices: &[DiscoveredDevice],
    mut component_id_for: impl FnMut(u8) -> u64,
    mut name_for: impl FnMut(u8) -> String,
) -> Result<Vec<crate::device_manager::DeviceCreatePlan>, crate::device_manager::DeviceManagerError> {
    let requests: Vec<_> = devices.iter().map(|device| {
        crate::device_manager::DeviceCreateRequest {
            component_id: component_id_for(device.unit_id),
            name: name_for(device.unit_id),
            parent_kind,
            parent_id,
            device_address: u16::from(device.unit_id),
        }
    }).collect();
    crate::device_manager::plan_device_creation_batch(manager, &requests)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryImportMode {
    /// Keep existing Station devices and append only the newly discovered set.
    Append,
    /// Replace devices owned by this manager subtree. Existing devices with
    /// Point Manager children are rejected; callers must detach those proxies
    /// explicitly before replacement can commit.
    ReplaceExisting,
}

/// Commit a completed Discover result into the owning Niagara Device Manager.
/// Both removal and creation are applied to a cloned Station tree, so any
/// invalid ID, address, parent, or non-empty existing device leaves the live
/// tree unchanged. Replace never cascades through Point Manager proxies.
pub fn commit_discovered_device_import(
    root: &mut crate::tree::ModbusTreeNode,
    manager: crate::device_manager::DeviceManagerKind,
    parent_kind: crate::tree::ModbusTreeKind,
    parent_id: u64,
    devices: &[DiscoveredDevice],
    mode: DiscoveryImportMode,
    mut component_id_for: impl FnMut(u8) -> u64,
    mut name_for: impl FnMut(u8) -> String,
) -> Result<Vec<u64>, crate::device_manager::DeviceManagerError> {
    use crate::device_manager::{commit_device_creation_batch, commit_device_removal_batch};
    use crate::tree::{is_legal_parent, ModbusTreeKind};

    if !is_legal_parent(manager.device_kind(), parent_kind) {
        return Err(crate::device_manager::DeviceManagerError::IllegalParent {
            child: manager.device_kind(), parent: parent_kind,
        });
    }
    let actual_parent = root.find(parent_id)
        .ok_or(crate::device_manager::DeviceManagerError::UnknownParent(parent_id))?;
    if actual_parent.kind != parent_kind {
        return Err(crate::device_manager::DeviceManagerError::IllegalParent {
            child: manager.device_kind(), parent: actual_parent.kind,
        });
    }
    // An empty Learn result is not an instruction to erase the manager.
    if devices.is_empty() { return Ok(Vec::new()); }

    let mut candidate = root.clone();
    if mode == DiscoveryImportMode::ReplaceExisting {
        fn collect_devices(node: &crate::tree::ModbusTreeNode, kind: ModbusTreeKind, out: &mut Vec<u64>) {
            for child in &node.children {
                if child.kind == kind { out.push(child.id); }
                collect_devices(child, kind, out);
            }
        }
        let mut existing = Vec::new();
        collect_devices(candidate.find(parent_id).expect("parent validated above"), manager.device_kind(), &mut existing);
        if !existing.is_empty() {
            commit_device_removal_batch(&mut candidate, manager, &existing)?;
        }
    }

    let plans = plan_discovered_device_import(
        manager, parent_kind, parent_id, devices,
        &mut component_id_for, &mut name_for,
    )?;
    let created = commit_device_creation_batch(&mut candidate, &plans)?;
    *root = candidate;
    Ok(created)
}

impl DiscoveryRequest {
    pub fn validate(&self) -> Result<(), DiscoveryError> {
        if self.first_unit_id == 0 || self.last_unit_id > 247
            || self.first_unit_id > self.last_unit_id
        {
            return Err(DiscoveryError::InvalidUnitRange {
                first: self.first_unit_id,
                last: self.last_unit_id,
            });
        }
        if self.page_size == 0 {
            return Err(DiscoveryError::InvalidPageSize);
        }
        Ok(())
    }
}

impl DiscoveryJob {
    pub fn new(request: DiscoveryRequest) -> Result<Self, DiscoveryError> {
        request.validate()?;
        let next_probe_unit_id = Some(request.first_unit_id);
        Ok(Self {
            request,
            phase: DiscoveryPhase::Queued,
            devices: BTreeMap::new(),
            failure: None,
            next_probe_unit_id,
            in_flight_unit_id: None,
            attempted_count: 0,
            responsive_count: 0,
        })
    }

    pub fn phase(&self) -> DiscoveryPhase { self.phase }
    pub fn failure(&self) -> Option<&str> { self.failure.as_deref() }
    pub fn discovered_count(&self) -> usize { self.devices.len() }
    pub fn attempted_count(&self) -> usize { self.attempted_count }
    pub fn responsive_count(&self) -> usize { self.responsive_count }
    pub fn in_flight_unit_id(&self) -> Option<u8> { self.in_flight_unit_id }
    /// True only when the scan cursor is exhausted and no request is in flight.
    /// Host uses this to transition the active Learn job to Completed.
    pub fn scan_exhausted(&self) -> bool {
        self.phase == DiscoveryPhase::Running
            && self.next_probe_unit_id.is_none()
            && self.in_flight_unit_id.is_none()
    }

    /// Hand the next Unit ID to the transport Host. The Host performs the
    /// profile-specific probe and reports a response with record(); silence
    /// is handled by the Host as a completed no-response attempt.
    pub fn next_probe_unit_id(&mut self) -> Result<Option<u8>, DiscoveryError> {
        if self.phase != DiscoveryPhase::Running {
            return Err(DiscoveryError::InvalidPhase(self.phase));
        }
        if let Some(unit_id) = self.in_flight_unit_id {
            return Err(DiscoveryError::ProbeAlreadyInFlight(unit_id));
        }
        let Some(unit_id) = self.next_probe_unit_id else { return Ok(None) };
        self.in_flight_unit_id = Some(unit_id);
        Ok(Some(unit_id))
    }

    /// Reserve the next Unit ID and build its explicit wire read request.
    /// Strategy validation happens before the Unit ID is leased.
    pub fn next_probe_request(
        &mut self,
        strategy: &DiscoveryProbeStrategy,
    ) -> Result<Option<crate::protocol::ReadRequest>, DiscoveryError> {
        strategy.validate()?;
        let Some(unit_id) = self.next_probe_unit_id()? else { return Ok(None) };
        match strategy.request(unit_id) {
            Ok(request) => Ok(Some(request)),
            Err(error) => {
                self.in_flight_unit_id = None;
                Err(error)
            }
        }
    }

    /// Convert a decoded transport response into durable discovery evidence.
    /// The caller invokes this only for the matching TCP transaction or serial
    /// response; a valid matching Modbus exception is positive device evidence.
    pub fn record_probe_response(
        &mut self,
        unit_id: u8,
        strategy: &DiscoveryProbeStrategy,
        response: &crate::protocol::DecodedResponse,
    ) -> Result<bool, DiscoveryError> {
        strategy.validate()?;
        let data = match response {
            crate::protocol::DecodedResponse::ReadBits { function_code, data }
                if *function_code == strategy.function_code && strategy.function_code <= 2 => data.clone(),
            crate::protocol::DecodedResponse::ReadRegisters { function_code, data }
                if *function_code == strategy.function_code && (3..=4).contains(function_code) => data.clone(),
            crate::protocol::DecodedResponse::Exception { function_code, exception_code }
                if *function_code == strategy.function_code => {
                    vec![strategy.function_code | 0x80, *exception_code]
                }
            _ => return Err(DiscoveryError::UnexpectedProbeResponse {
                function_code: strategy.function_code,
            }),
        };
        self.record(DiscoveryObservation {
            unit_id,
            probe_id: strategy.probe_id.clone(),
            response: data,
        })
    }

    pub fn start(&mut self) -> Result<(), DiscoveryError> {
        if self.phase != DiscoveryPhase::Queued {
            return Err(DiscoveryError::InvalidPhase(self.phase));
        }
        self.phase = DiscoveryPhase::Running;
        Ok(())
    }

    /// Release a reserved Unit ID when the Host could not enqueue its frame.
    /// The cursor and attempt counter are unchanged, so the same probe can retry.
    pub fn release_probe_for_retry(&mut self, unit_id: u8) -> Result<(), DiscoveryError> {
        match self.in_flight_unit_id {
            Some(expected) if expected == unit_id => {
                self.in_flight_unit_id = None;
                Ok(())
            }
            Some(expected) => Err(DiscoveryError::ProbeResultUnitMismatch {
                expected, actual: unit_id,
            }),
            None => Err(DiscoveryError::NoProbeInFlight),
        }
    }

    /// Record one successful transport observation. Repeated identical
    /// observations are idempotent; conflicting bytes for the same probe are
    /// rejected rather than silently overwriting evidence.
    pub fn record(&mut self, observation: DiscoveryObservation) -> Result<bool, DiscoveryError> {
        if self.phase != DiscoveryPhase::Running {
            return Err(DiscoveryError::InvalidPhase(self.phase));
        }
        let unit_id = observation.unit_id;
        if !(1..=247).contains(&unit_id) {
            return Err(DiscoveryError::UnitIdOutOfRange(unit_id));
        }
        if unit_id < self.request.first_unit_id || unit_id > self.request.last_unit_id {
            return Err(DiscoveryError::UnitIdOutsideRequestedRange(unit_id));
        }
        if observation.probe_id.trim().is_empty() {
            return Err(DiscoveryError::EmptyProbeId);
        }

        // A delayed callback from an earlier Unit ID must never be accepted
        // merely because its evidence is already present. Duplicate evidence is
        // idempotent only when it belongs to the currently leased probe, or
        // when no probe is in flight (a caller replaying a completed result).
        if let Some(expected) = self.in_flight_unit_id {
            if expected != unit_id {
                return Err(DiscoveryError::ProbeResultUnitMismatch {
                    expected,
                    actual: unit_id,
                });
            }
        }

        if let Some(existing) = self.devices.get(&unit_id)
            .and_then(|items| items.iter().find(|item| item.probe_id == observation.probe_id))
        {
            if existing.response != observation.response {
                return Err(DiscoveryError::ConflictingObservation {
                    unit_id,
                    probe_id: observation.probe_id,
                });
            }
            if self.in_flight_unit_id == Some(unit_id) {
                self.acknowledge_probe(unit_id)?;
            }
            return Ok(false);
        }

        self.acknowledge_probe(unit_id)?;
        let observations = self.devices.entry(unit_id).or_default();
        observations.push(observation);
        observations.sort_by(|a, b| a.probe_id.cmp(&b.probe_id));
        self.responsive_count = self.devices.len();
        Ok(true)
    }

    fn acknowledge_probe(&mut self, unit_id: u8) -> Result<(), DiscoveryError> {
        match self.in_flight_unit_id {
            Some(expected) if expected == unit_id => {
                self.in_flight_unit_id = None;
                self.attempted_count = self.attempted_count.saturating_add(1);
                self.next_probe_unit_id = if unit_id == self.request.last_unit_id {
                    None
                } else {
                    unit_id.checked_add(1)
                };
                Ok(())
            }
            Some(expected) => Err(DiscoveryError::ProbeResultUnitMismatch { expected, actual: unit_id }),
            None => Err(DiscoveryError::NoProbeInFlight),
        }
    }

    /// A timeout/no-response is a completed probe attempt, not a discovered device.
    /// This keeps silent Unit IDs from blocking the scan cursor.
    pub fn record_no_response(&mut self, unit_id: u8) -> Result<(), DiscoveryError> {
        if self.phase != DiscoveryPhase::Running {
            return Err(DiscoveryError::InvalidPhase(self.phase));
        }
        self.acknowledge_probe(unit_id)
    }

    pub fn complete(&mut self) -> Result<(), DiscoveryError> {
        if self.phase != DiscoveryPhase::Running {
            return Err(DiscoveryError::InvalidPhase(self.phase));
        }
        if self.next_probe_unit_id.is_some() || self.in_flight_unit_id.is_some() {
            return Err(DiscoveryError::IncompleteScan {
                next_unit_id: self.next_probe_unit_id,
                in_flight: self.in_flight_unit_id,
            });
        }
        self.phase = DiscoveryPhase::Completed;
        Ok(())
    }

    pub fn cancel(&mut self) -> Result<(), DiscoveryError> {
        if !matches!(self.phase, DiscoveryPhase::Queued | DiscoveryPhase::Running) {
            return Err(DiscoveryError::InvalidPhase(self.phase));
        }
        self.phase = DiscoveryPhase::Cancelled;
        Ok(())
    }

    pub fn fail(&mut self, reason: impl Into<String>) -> Result<(), DiscoveryError> {
        if !matches!(self.phase, DiscoveryPhase::Queued | DiscoveryPhase::Running) {
            return Err(DiscoveryError::InvalidPhase(self.phase));
        }
        let reason = reason.into();
        if reason.trim().is_empty() {
            return Err(DiscoveryError::EmptyFailureReason);
        }
        self.failure = Some(reason);
        self.phase = DiscoveryPhase::Failed;
        Ok(())
    }

    /// Stable Unit-ID ordering makes pages deterministic across repeated reads.
    /// The caller may request any offset; page size is fixed by the job request.
    pub fn page(&self, offset: usize) -> DiscoveryPage {
        let total = self.devices.len();
        let items: Vec<_> = self.devices.iter()
            .skip(offset)
            .take(self.request.page_size)
            .map(|(&unit_id, observations)| DiscoveredDevice {
                unit_id,
                observations: observations.clone(),
            })
            .collect();
        let next_offset = if offset.saturating_add(items.len()) < total {
            Some(offset.saturating_add(items.len()))
        } else {
            None
        };
        DiscoveryPage { items, next_offset, total }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> DiscoveryJob {
        DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 1,
            last_unit_id: 10,
            page_size: 2,
        }).unwrap()
    }

    fn observation(unit_id: u8, probe_id: &str, response: &[u8]) -> DiscoveryObservation {
        DiscoveryObservation {
            unit_id,
            probe_id: probe_id.to_owned(),
            response: response.to_vec(),
        }
    }

    #[test]
    fn explicit_probe_strategy_builds_read_request_without_guessing_registers() {
        let strategy = DiscoveryProbeStrategy {
            probe_id: "configured-identification-read".into(),
            function_code: 3,
            start_address: 0x1234,
            quantity: 2,
        };
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 7, last_unit_id: 8, page_size: 10,
        }).unwrap();
        job.start().unwrap();
        let request = job.next_probe_request(&strategy).unwrap().unwrap();
        assert_eq!(request, crate::protocol::ReadRequest::new(7, 3, 0x1234, 2));
        assert_eq!(job.in_flight_unit_id(), Some(7));
    }

    #[test]
    fn probe_response_is_recorded_only_for_matching_read_function() {
        let strategy = DiscoveryProbeStrategy {
            probe_id: "configured-register-read".into(),
            function_code: 4,
            start_address: 10,
            quantity: 2,
        };
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 4, last_unit_id: 4, page_size: 1,
        }).unwrap();
        job.start().unwrap();
        job.next_probe_request(&strategy).unwrap();
        assert!(job.record_probe_response(4, &strategy,
            &crate::protocol::DecodedResponse::ReadRegisters {
                function_code: 4, data: vec![0x12, 0x34, 0x56, 0x78],
            }).unwrap());
        assert_eq!(job.page(0).items[0].observations[0].response,
            vec![0x12, 0x34, 0x56, 0x78]);
    }

    #[test]
    fn valid_modbus_exception_is_positive_device_discovery_evidence() {
        let strategy = DiscoveryProbeStrategy {
            probe_id: "configured-coil-read".into(),
            function_code: 1,
            start_address: 0,
            quantity: 8,
        };
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 2, last_unit_id: 2, page_size: 1,
        }).unwrap();
        job.start().unwrap();
        job.next_probe_request(&strategy).unwrap();
        assert!(job.record_probe_response(2, &strategy,
            &crate::protocol::DecodedResponse::Exception {
                function_code: 1, exception_code: 2,
            }).unwrap());
        assert_eq!(job.discovered_count(), 1);
        assert_eq!(job.page(0).items[0].observations[0].response, vec![0x81, 2]);
        assert_eq!(job.in_flight_unit_id(), None);
    }

    #[test]
    fn scan_exhaustion_requires_last_probe_to_be_acknowledged() {
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 9, last_unit_id: 9, page_size: 1,
        }).unwrap();
        job.start().unwrap();
        assert!(!job.scan_exhausted());
        job.next_probe_unit_id().unwrap();
        assert!(!job.scan_exhausted());
        job.record_no_response(9).unwrap();
        assert!(job.scan_exhausted());
        job.complete().unwrap();
        assert!(!job.scan_exhausted());
    }

    #[test]
    fn invalid_probe_strategy_does_not_lease_a_unit_id() {
        let strategy = DiscoveryProbeStrategy {
            probe_id: "bad-read".into(), function_code: 3,
            start_address: 0, quantity: 126,
        };
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 1, last_unit_id: 1, page_size: 1,
        }).unwrap();
        job.start().unwrap();
        assert!(matches!(job.next_probe_request(&strategy),
            Err(DiscoveryError::InvalidProbeStrategy { .. })));
        assert_eq!(job.in_flight_unit_id(), None);
        assert_eq!(job.attempted_count(), 0);
    }

    #[test]
    fn discovery_import_append_preserves_existing_devices() {
        let mut root = crate::tree::ModbusTreeNode::new(10, crate::tree::ModbusTreeKind::TcpClientNetwork);
        root.add_child(crate::tree::ModbusTreeNode::new(90, crate::tree::ModbusTreeKind::TcpDevice)).unwrap();
        let devices = [DiscoveredDevice { unit_id: 7, observations: vec![observation(7, "fc03", &[1, 2])] }];
        let created = commit_discovered_device_import(
            &mut root, crate::device_manager::DeviceManagerKind::TcpClient,
            crate::tree::ModbusTreeKind::TcpClientNetwork, 10, &devices,
            DiscoveryImportMode::Append, |unit| 100 + u64::from(unit),
            |unit| format!("Learned {unit}"),
        ).unwrap();
        assert_eq!(created, vec![107]);
        assert!(root.find(90).is_some());
        assert!(root.find(107).is_some());
    }

    #[test]
    fn discovery_import_replace_is_atomic_and_manager_scoped() {
        let mut root = crate::tree::ModbusTreeNode::new(10, crate::tree::ModbusTreeKind::TcpClientNetwork);
        root.add_child(crate::tree::ModbusTreeNode::new(90, crate::tree::ModbusTreeKind::TcpDevice)).unwrap();
        let devices = [DiscoveredDevice { unit_id: 7, observations: vec![observation(7, "fc03", &[1, 2])] }];
        let created = commit_discovered_device_import(
            &mut root, crate::device_manager::DeviceManagerKind::TcpClient,
            crate::tree::ModbusTreeKind::TcpClientNetwork, 10, &devices,
            DiscoveryImportMode::ReplaceExisting, |unit| 100 + u64::from(unit),
            |unit| format!("Learned {unit}"),
        ).unwrap();
        assert_eq!(created, vec![107]);
        assert!(root.find(90).is_none());
        assert!(root.find(107).is_some());
    }

    #[test]
    fn empty_replace_discovery_is_a_noop() {
        let mut root = crate::tree::ModbusTreeNode::new(10, crate::tree::ModbusTreeKind::TcpClientNetwork);
        root.add_child(crate::tree::ModbusTreeNode::new(90, crate::tree::ModbusTreeKind::TcpDevice)).unwrap();
        let before = root.clone();
        let created = commit_discovered_device_import(
            &mut root, crate::device_manager::DeviceManagerKind::TcpClient,
            crate::tree::ModbusTreeKind::TcpClientNetwork, 10, &[],
            DiscoveryImportMode::ReplaceExisting, |unit| 100 + u64::from(unit),
            |unit| format!("Learned {unit}"),
        ).unwrap();
        assert!(created.is_empty());
        assert_eq!(root, before);
    }

    #[test]
    fn discovery_import_replace_refuses_to_delete_devices_with_point_extensions() {
        let mut root = crate::tree::ModbusTreeNode::new(10, crate::tree::ModbusTreeKind::TcpClientNetwork);
        let mut existing = crate::tree::ModbusTreeNode::new(90, crate::tree::ModbusTreeKind::TcpDevice);
        existing.add_child(crate::tree::ModbusTreeNode::new(91, crate::tree::ModbusTreeKind::ClientPointDeviceExt)).unwrap();
        root.add_child(existing).unwrap();
        let before = root.clone();
        let devices = [DiscoveredDevice { unit_id: 7, observations: vec![observation(7, "fc03", &[1, 2])] }];
        assert_eq!(
            commit_discovered_device_import(
                &mut root, crate::device_manager::DeviceManagerKind::TcpClient,
                crate::tree::ModbusTreeKind::TcpClientNetwork, 10, &devices,
                DiscoveryImportMode::ReplaceExisting, |unit| 100 + u64::from(unit),
                |unit| format!("Learned {unit}"),
            ),
            Err(crate::device_manager::DeviceManagerError::DeviceHasChildren(90)),
        );
        assert_eq!(root, before, "failed Replace must leave the entire Station tree unchanged");
    }

    #[test]
    fn discovery_results_flow_into_niagara_device_manager_plans() {
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 1, last_unit_id: 5, page_size: 10,
        }).unwrap();
        job.start().unwrap();
        job.next_probe_unit_id().unwrap();
        job.record(DiscoveryObservation {
            unit_id: 1, probe_id: "probe".into(), response: vec![1],
        }).unwrap();
        job.next_probe_unit_id().unwrap();
        job.record_no_response(2).unwrap();
        job.next_probe_unit_id().unwrap();
        job.record(DiscoveryObservation {
            unit_id: 3, probe_id: "probe".into(), response: vec![3],
        }).unwrap();
        let page = job.page(0);
        let plans = plan_discovered_device_import(
            crate::device_manager::DeviceManagerKind::TcpClient,
            crate::tree::ModbusTreeKind::TcpClientNetwork,
            10,
            &page.items,
            |unit_id| 100 + u64::from(unit_id),
            |unit_id| format!("Discovered {unit_id}"),
        ).unwrap();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].component_id, 101);
        assert_eq!(plans[0].device_address, 1);
        assert_eq!(plans[1].component_id, 103);
        assert_eq!(plans[1].device_address, 3);

        let mut station_tree = crate::tree::ModbusTreeNode::new(
            10, crate::tree::ModbusTreeKind::TcpClientNetwork,
        );
        assert_eq!(
            crate::device_manager::commit_device_creation_batch(&mut station_tree, &plans),
            Ok(vec![101, 103]),
        );
        assert_eq!(station_tree.find(101).unwrap().kind, crate::tree::ModbusTreeKind::TcpDevice);
        assert_eq!(station_tree.find(103).unwrap().kind, crate::tree::ModbusTreeKind::TcpDevice);
    }

    #[test]
    fn discovery_import_reuses_device_manager_parent_and_unit_id_validation() {
        let device = DiscoveredDevice {
            unit_id: 8,
            observations: vec![observation(8, "probe", &[8])],
        };
        assert!(matches!(
            plan_discovered_device_import(
                crate::device_manager::DeviceManagerKind::TcpClient,
                crate::tree::ModbusTreeKind::ServerNetwork,
                10,
                &[device],
                |_| 88,
                |_| "Wrong network".to_owned(),
            ),
            Err(crate::device_manager::DeviceManagerError::IllegalParent { .. })
        ));
    }

    #[test]
    fn discovery_job_validates_unit_range_and_page_size() {
        assert_eq!(
            DiscoveryJob::new(DiscoveryRequest { first_unit_id: 0, last_unit_id: 10, page_size: 2 }).unwrap_err(),
            DiscoveryError::InvalidUnitRange { first: 0, last: 10 }
        );
        assert_eq!(
            DiscoveryJob::new(DiscoveryRequest { first_unit_id: 1, last_unit_id: 248, page_size: 2 }).unwrap_err(),
            DiscoveryError::InvalidUnitRange { first: 1, last: 248 }
        );
        assert_eq!(
            DiscoveryJob::new(DiscoveryRequest { first_unit_id: 1, last_unit_id: 10, page_size: 0 }).unwrap_err(),
            DiscoveryError::InvalidPageSize
        );
    }

    #[test]
    fn discovery_deduplicates_retries_and_rejects_conflicting_evidence() {
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 3, last_unit_id: 3, page_size: 2,
        }).unwrap();
        job.start().unwrap();
        job.next_probe_unit_id().unwrap();
        assert!(job.record(observation(3, "read-device-id", &[1, 2])).unwrap());
        assert!(!job.record(observation(3, "read-device-id", &[1, 2])).unwrap());
        assert_eq!(job.discovered_count(), 1);
        assert_eq!(
            job.record(observation(3, "read-device-id", &[9])).unwrap_err(),
            DiscoveryError::ConflictingObservation { unit_id: 3, probe_id: "read-device-id".to_owned() }
        );
        assert_eq!(job.attempted_count(), 1);
        assert_eq!(job.page(0).items[0].observations.len(), 1);
    }

    #[test]
    fn duplicate_evidence_cannot_acknowledge_or_bypass_another_unit_probe() {
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 1,
            last_unit_id: 2,
            page_size: 10,
        }).unwrap();
        job.start().unwrap();

        assert_eq!(job.next_probe_unit_id().unwrap(), Some(1));
        job.record(observation(1, "read-holding-register", &[0, 7])).unwrap();

        assert_eq!(job.next_probe_unit_id().unwrap(), Some(2));
        assert_eq!(
            job.record(observation(1, "read-holding-register", &[0, 7])),
            Err(DiscoveryError::ProbeResultUnitMismatch { expected: 2, actual: 1 }),
        );
        assert_eq!(job.in_flight_unit_id(), Some(2));
        assert_eq!(job.attempted_count(), 1);

        job.record_no_response(2).unwrap();
        assert_eq!(job.attempted_count(), 2);
        // Replaying the completed observation remains idempotent.
        assert!(!job.record(observation(1, "read-holding-register", &[0, 7])).unwrap());
    }

    #[test]
    fn discovery_rejects_observations_outside_requested_range() {
        let mut job = job();
        job.start().unwrap();
        assert_eq!(
            job.record(observation(11, "probe", &[1])).unwrap_err(),
            DiscoveryError::UnitIdOutsideRequestedRange(11)
        );
        assert_eq!(
            job.record(observation(0, "probe", &[1])).unwrap_err(),
            DiscoveryError::UnitIdOutOfRange(0)
        );
        assert_eq!(
            job.record(observation(2, " ", &[1])).unwrap_err(),
            DiscoveryError::EmptyProbeId
        );
    }

    #[test]
    fn discovery_pages_are_stable_and_expose_next_offset() {
        let mut job = job();
        job.start().unwrap();
        for id in 1..=9 {
            job.next_probe_unit_id().unwrap();
            if [1, 2, 5, 7, 9].contains(&id) {
                job.record(observation(id, "probe", &[id])).unwrap();
            } else {
                job.record_no_response(id).unwrap();
            }
        }
        let first = job.page(0);
        assert_eq!(first.items.iter().map(|item| item.unit_id).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(first.next_offset, Some(2));
        assert_eq!(first.total, 5);
        let second = job.page(first.next_offset.unwrap());
        assert_eq!(second.items.iter().map(|item| item.unit_id).collect::<Vec<_>>(), vec![5, 7]);
        assert_eq!(second.next_offset, Some(4));
        let third = job.page(second.next_offset.unwrap());
        assert_eq!(third.items.iter().map(|item| item.unit_id).collect::<Vec<_>>(), vec![9]);
        assert_eq!(third.next_offset, None);
    }

    #[test]
    fn discovery_terminal_states_reject_late_transport_callbacks() {
        let mut cancelled = job();
        cancelled.start().unwrap();
        cancelled.cancel().unwrap();
        assert_eq!(cancelled.phase(), DiscoveryPhase::Cancelled);
        assert_eq!(cancelled.record(observation(1, "probe", &[1])), Err(DiscoveryError::InvalidPhase(DiscoveryPhase::Cancelled)));

        let mut failed = job();
        failed.start().unwrap();
        failed.fail("serial port disconnected").unwrap();
        assert_eq!(failed.phase(), DiscoveryPhase::Failed);
        assert_eq!(failed.failure(), Some("serial port disconnected"));
        assert_eq!(failed.complete(), Err(DiscoveryError::InvalidPhase(DiscoveryPhase::Failed)));

        let mut complete = job();
        complete.start().unwrap();
        for unit_id in 1..=10 {
            assert_eq!(complete.next_probe_unit_id().unwrap(), Some(unit_id));
            complete.record_no_response(unit_id).unwrap();
        }
        complete.complete().unwrap();
        assert_eq!(complete.cancel(), Err(DiscoveryError::InvalidPhase(DiscoveryPhase::Completed)));
    }
    #[test]
    fn discovery_requires_host_ack_before_advancing_and_counts_silent_units() {
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 1, last_unit_id: 3, page_size: 10,
        }).unwrap();
        job.start().unwrap();
        assert_eq!(job.next_probe_unit_id().unwrap(), Some(1));
        assert_eq!(job.next_probe_unit_id(), Err(DiscoveryError::ProbeAlreadyInFlight(1)));
        assert_eq!(job.record_no_response(2), Err(DiscoveryError::ProbeResultUnitMismatch { expected: 1, actual: 2 }));
        job.record_no_response(1).unwrap();
        assert_eq!(job.attempted_count(), 1);
        assert_eq!(job.next_probe_unit_id().unwrap(), Some(2));
        job.record(DiscoveryObservation { unit_id: 2, probe_id: "probe".into(), response: vec![2] }).unwrap();
        assert_eq!(job.responsive_count(), 1);
        assert_eq!(job.next_probe_unit_id().unwrap(), Some(3));
        job.record_no_response(3).unwrap();
        assert_eq!(job.attempted_count(), 3);
        assert_eq!(job.next_probe_unit_id().unwrap(), None);
        job.complete().unwrap();
        assert_eq!(job.phase(), DiscoveryPhase::Completed);
    }

    #[test]
    fn discovery_cannot_complete_with_pending_or_unissued_probes() {
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 10, last_unit_id: 11, page_size: 10,
        }).unwrap();
        job.start().unwrap();
        assert_eq!(job.complete(), Err(DiscoveryError::IncompleteScan { next_unit_id: Some(10), in_flight: None }));
        job.next_probe_unit_id().unwrap();
        assert_eq!(job.complete(), Err(DiscoveryError::IncompleteScan { next_unit_id: Some(10), in_flight: Some(10) }));
    }

    #[test]
    fn discovery_issues_each_requested_unit_id_once_in_order() {
        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 246,
            last_unit_id: 247,
            page_size: 10,
        }).unwrap();
        job.start().unwrap();
        assert_eq!(job.next_probe_unit_id().unwrap(), Some(246));
        job.record_no_response(246).unwrap();
        assert_eq!(job.next_probe_unit_id().unwrap(), Some(247));
        job.record_no_response(247).unwrap();
        assert_eq!(job.next_probe_unit_id().unwrap(), None);
        assert_eq!(job.next_probe_unit_id().unwrap(), None);
        job.complete().unwrap();
    }

}

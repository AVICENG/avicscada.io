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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryJob {
    request: DiscoveryRequest,
    phase: DiscoveryPhase,
    devices: BTreeMap<u8, Vec<DiscoveryObservation>>,
    failure: Option<String>,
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
        Ok(Self {
            request,
            phase: DiscoveryPhase::Queued,
            devices: BTreeMap::new(),
            failure: None,
        })
    }

    pub fn phase(&self) -> DiscoveryPhase { self.phase }
    pub fn failure(&self) -> Option<&str> { self.failure.as_deref() }
    pub fn discovered_count(&self) -> usize { self.devices.len() }

    pub fn start(&mut self) -> Result<(), DiscoveryError> {
        if self.phase != DiscoveryPhase::Queued {
            return Err(DiscoveryError::InvalidPhase(self.phase));
        }
        self.phase = DiscoveryPhase::Running;
        Ok(())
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

        let observations = self.devices.entry(unit_id).or_default();
        if let Some(existing) = observations.iter().find(|item| item.probe_id == observation.probe_id) {
            if existing.response == observation.response {
                return Ok(false);
            }
            return Err(DiscoveryError::ConflictingObservation {
                unit_id,
                probe_id: observation.probe_id,
            });
        }
        observations.push(observation);
        observations.sort_by(|a, b| a.probe_id.cmp(&b.probe_id));
        Ok(true)
    }

    pub fn complete(&mut self) -> Result<(), DiscoveryError> {
        if self.phase != DiscoveryPhase::Running {
            return Err(DiscoveryError::InvalidPhase(self.phase));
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

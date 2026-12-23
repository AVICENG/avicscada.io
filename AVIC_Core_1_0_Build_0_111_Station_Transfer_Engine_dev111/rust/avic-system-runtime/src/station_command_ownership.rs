//! Station-wide command arbitration ownership.
//!
//! This is deliberately distinct from BACnet Priority_Array slot ownership.
//! Sources must be registered by trusted Station startup before an arbitration
//! snapshot is available. Until every source is present, callers receive no
//! snapshot and physical command admission must fail closed.

use crate::command_admission::{ArbitrationSnapshot, CommandOwner, CommandPriority};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StationCommandSource {
    Schedule,
    Fbd,
    Operator,
    Safety,
    RemoteStation,
    InternalService,
}

impl StationCommandSource {
    pub const REQUIRED: [Self; 6] = [
        Self::Schedule,
        Self::Fbd,
        Self::Operator,
        Self::Safety,
        Self::RemoteStation,
        Self::InternalService,
    ];

    pub fn priority(self) -> CommandPriority {
        match self {
            Self::Schedule => CommandPriority::Schedule,
            Self::Fbd => CommandPriority::Fbd,
            Self::Operator | Self::RemoteStation | Self::InternalService => CommandPriority::Operator,
            Self::Safety => CommandPriority::Safety,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationCommandOwner {
    pub point_id: String,
    pub command_id: String,
    pub source: StationCommandSource,
    pub source_id: String,
    pub generation: u64,
    pub fencing_epoch: u64,
    pub expires_at_ns: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationCommandOwnershipError {
    InvalidConfiguration,
    SourceNotRegistered,
    DuplicateSource,
    IncompleteSourceRegistry,
    InvalidOwner,
    OwnerConflict,
    StaleOwner,
    Expired,
    OwnerExpired,
    PriorityNotPermitted,
}

#[derive(Clone, Debug)]
pub struct StationCommandOwnership {
    generation: u64,
    fencing_epoch: u64,
    registered_sources: BTreeMap<StationCommandSource, BTreeSet<String>>,
    owners: BTreeMap<String, StationCommandOwner>,
}

impl StationCommandOwnership {
    pub fn new(generation: u64, fencing_epoch: u64) -> Result<Self, StationCommandOwnershipError> {
        if generation == 0 || fencing_epoch == 0 {
            return Err(StationCommandOwnershipError::InvalidConfiguration);
        }
        Ok(Self {
            generation,
            fencing_epoch,
            registered_sources: BTreeMap::new(),
            owners: BTreeMap::new(),
        })
    }

    /// Register a source only from trusted Station composition, never from an API request.
    pub fn register_source(
        &mut self,
        source: StationCommandSource,
        source_id: String,
    ) -> Result<(), StationCommandOwnershipError> {
        if source_id.trim().is_empty()
            || source_id.len() > 128
            || source_id.bytes().any(|b| b.is_ascii_control())
        {
            return Err(StationCommandOwnershipError::InvalidOwner);
        }
        let ids = self.registered_sources.entry(source).or_default();
        if !ids.insert(source_id) {
            return Err(StationCommandOwnershipError::DuplicateSource);
        }
        Ok(())
    }

    pub fn ready(&self) -> bool {
        StationCommandSource::REQUIRED
            .iter()
            .all(|source| self.registered_sources.get(source).is_some_and(|ids| !ids.is_empty()))
    }

    pub fn arbitration_snapshot(
        &self,
        point_id: &str,
        now_ns: u64,
    ) -> Result<ArbitrationSnapshot, StationCommandOwnershipError> {
        if !self.ready() {
            return Err(StationCommandOwnershipError::IncompleteSourceRegistry);
        }
        let owner = self.owners.get(point_id);
        if owner.is_some_and(|owner| owner.expires_at_ns <= now_ns) {
            // Expiry is not proof that the physical output was relinquished.
            // Keep the stale owner fenced until an explicit reconciliation path.
            return Err(StationCommandOwnershipError::OwnerExpired);
        }
        Ok(ArbitrationSnapshot {
            active_generation: self.generation,
            active_fencing_epoch: self.fencing_epoch,
            owner: owner.map(|owner| CommandOwner {
                command_id: owner.command_id.clone(),
                // Existing admission primitive calls this principal_id. It is
                // the trusted source identity here, not a user-supplied principal.
                principal_id: owner.source_id.clone(),
                priority: owner.source.priority(),
            }),
        })
    }

    pub fn acquire(
        &mut self,
        owner: StationCommandOwner,
        now_ns: u64,
    ) -> Result<(), StationCommandOwnershipError> {
        self.validate_owner(&owner, now_ns)?;
        if self.owners.contains_key(&owner.point_id) {
            return Err(StationCommandOwnershipError::OwnerConflict);
        }
        self.owners.insert(owner.point_id.clone(), owner);
        Ok(())
    }

    /// Preemption is explicit, exact-owner scoped, and only permits a strictly
    /// higher trusted source priority. Callers must audit before invoking.
    pub fn transfer(
        &mut self,
        previous: &StationCommandOwner,
        next: StationCommandOwner,
        now_ns: u64,
    ) -> Result<(), StationCommandOwnershipError> {
        self.validate_owner(&next, now_ns)?;
        if previous.point_id != next.point_id
            || self.owners.get(&previous.point_id) != Some(previous)
            || previous.generation != self.generation
            || previous.fencing_epoch != self.fencing_epoch
        {
            return Err(StationCommandOwnershipError::StaleOwner);
        }
        if next.source.priority() <= previous.source.priority() {
            return Err(StationCommandOwnershipError::PriorityNotPermitted);
        }
        self.owners.insert(next.point_id.clone(), next);
        Ok(())
    }

    pub fn release(
        &mut self,
        expected: &StationCommandOwner,
    ) -> Result<(), StationCommandOwnershipError> {
        if self.owners.get(&expected.point_id) != Some(expected) {
            return Err(StationCommandOwnershipError::StaleOwner);
        }
        self.owners.remove(&expected.point_id);
        Ok(())
    }

    pub fn owner(&self, point_id: &str) -> Option<&StationCommandOwner> {
        self.owners.get(point_id)
    }

    fn validate_owner(
        &self,
        owner: &StationCommandOwner,
        now_ns: u64,
    ) -> Result<(), StationCommandOwnershipError> {
        if !self.ready() {
            return Err(StationCommandOwnershipError::IncompleteSourceRegistry);
        }
        if owner.point_id.trim().is_empty()
            || owner.command_id.trim().is_empty()
            || owner.source_id.trim().is_empty()
            || owner.point_id.len() > 256
            || owner.command_id.len() > 128
            || owner.source_id.len() > 128
            || owner.point_id.bytes().any(|b| b.is_ascii_control())
            || owner.command_id.bytes().any(|b| b.is_ascii_control())
            || owner.source_id.bytes().any(|b| b.is_ascii_control())
            || owner.generation != self.generation
            || owner.fencing_epoch != self.fencing_epoch
            || !self.registered_sources.get(&owner.source).is_some_and(|ids| ids.contains(&owner.source_id))
        {
            return Err(StationCommandOwnershipError::InvalidOwner);
        }
        if owner.expires_at_ns <= now_ns {
            return Err(StationCommandOwnershipError::Expired);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> StationCommandOwnership {
        let mut state = StationCommandOwnership::new(7, 3).unwrap();
        for source in StationCommandSource::REQUIRED {
            state.register_source(source, format!("trusted-{source:?}")).unwrap();
        }
        state
    }

    fn owner(source: StationCommandSource, command_id: &str) -> StationCommandOwner {
        StationCommandOwner {
            point_id: "ahu.fan.enable".into(),
            command_id: command_id.into(),
            source,
            source_id: format!("trusted-{source:?}"),
            generation: 7,
            fencing_epoch: 3,
            expires_at_ns: 100,
        }
    }

    #[test]
    fn arbitration_is_unavailable_until_every_station_source_is_registered() {
        let mut state = StationCommandOwnership::new(7, 3).unwrap();
        assert_eq!(
            state.arbitration_snapshot("ahu.fan.enable", 10),
            Err(StationCommandOwnershipError::IncompleteSourceRegistry)
        );
        assert_eq!(
            state.acquire(owner(StationCommandSource::Operator, "op-1"), 10),
            Err(StationCommandOwnershipError::IncompleteSourceRegistry)
        );
        for source in StationCommandSource::REQUIRED {
            state.register_source(source, format!("trusted-{source:?}")).unwrap();
        }
        assert!(state.arbitration_snapshot("ahu.fan.enable", 10).is_ok());
    }

    #[test]
    fn operator_cannot_preempt_safety_and_safety_can_preempt_operator() {
        let mut state = ready();
        let operator = owner(StationCommandSource::Operator, "op-1");
        state.acquire(operator.clone(), 10).unwrap();
        let safety = owner(StationCommandSource::Safety, "safe-1");
        state.transfer(&operator, safety.clone(), 11).unwrap();
        let lower = owner(StationCommandSource::Operator, "op-2");
        assert_eq!(
            state.transfer(&safety, lower, 12),
            Err(StationCommandOwnershipError::PriorityNotPermitted)
        );
        assert_eq!(state.owner("ahu.fan.enable"), Some(&safety));
    }

    #[test]
    fn expired_owner_blocks_arb_until_explicit_reconciliation() {
        let mut state = ready();
        let mut expired = owner(StationCommandSource::Operator, "op-1");
        expired.expires_at_ns = 10;
        state.acquire(expired, 1).unwrap();
        assert_eq!(
            state.arbitration_snapshot("ahu.fan.enable", 10),
            Err(StationCommandOwnershipError::OwnerExpired)
        );
        assert_eq!(
            state.acquire(owner(StationCommandSource::Safety, "safe-1"), 11),
            Err(StationCommandOwnershipError::OwnerConflict)
        );
    }

    #[test]
    fn source_identity_generation_expiry_and_exact_release_are_enforced() {
        let mut state = ready();
        let mut invalid = owner(StationCommandSource::Operator, "op-1");
        invalid.source_id = "client-claimed-source".into();
        assert_eq!(state.acquire(invalid, 10), Err(StationCommandOwnershipError::InvalidOwner));
        let mut stale = owner(StationCommandSource::Operator, "op-1");
        stale.generation = 6;
        assert_eq!(state.acquire(stale, 10), Err(StationCommandOwnershipError::InvalidOwner));
        let mut expired = owner(StationCommandSource::Operator, "op-1");
        expired.expires_at_ns = 10;
        assert_eq!(state.acquire(expired, 10), Err(StationCommandOwnershipError::Expired));
        let current = owner(StationCommandSource::Operator, "op-2");
        state.acquire(current.clone(), 10).unwrap();
        let wrong = owner(StationCommandSource::Operator, "different-command");
        assert_eq!(state.release(&wrong), Err(StationCommandOwnershipError::StaleOwner));
        state.release(&current).unwrap();
        assert!(state.owner("ahu.fan.enable").is_none());
    }
}

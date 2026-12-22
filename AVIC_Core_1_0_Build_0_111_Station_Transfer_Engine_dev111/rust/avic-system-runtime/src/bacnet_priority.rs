//! Niagara-compatible BACnet priority ownership transitions.
//!
//! Niagara's PointCmd writes the new priority slot first and only then
//! relinquishes its previous lastWriteLevel. This coordinator makes that
//! ordering explicit. It is intentionally a Station-side primitive: the C
//! Worker performs protocol I/O, while Rust owns per-point command state.
//!
//! A failed/uncertain protocol step poisons the point until an independent
//! Priority_Array reconciliation is supplied. We never guess which slot is
//! active after a partial transition.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PriorityTransitionError {
    InvalidPoint,
    InvalidPriority,
    PointBusy,
    PointNeedsReconciliation,
    UnknownTransition,
    WrongTransitionPhase,
    TokenExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionPhase {
    WriteNewSlot,
    RelinquishPreviousSlot,
    Complete,
    ReconciliationRequired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PriorityTransition {
    pub token: u64,
    pub point_id: String,
    pub previous_priority: Option<u8>,
    pub requested_priority: u8,
    pub phase: TransitionPhase,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PointOwnership {
    last_write_level: Option<u8>,
    in_flight: Option<PriorityTransition>,
    needs_reconciliation: bool,
}

impl Default for PointOwnership {
    fn default() -> Self {
        Self {
            last_write_level: None,
            in_flight: None,
            needs_reconciliation: false,
        }
    }
}

/// Serializes Niagara-style lastWriteLevel transitions per canonical Point ID.
/// This type is deterministic and contains no protocol I/O or authorization;
/// callers must run LEASE/ARB/VALID admission before beginning a transition.
#[derive(Clone, Debug, Default)]
pub struct BacnetPriorityOwnership {
    points: BTreeMap<String, PointOwnership>,
    next_token: u64,
}

impl BacnetPriorityOwnership {
    pub fn begin_write(
        &mut self,
        point_id: &str,
        requested_priority: u8,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        if point_id.trim().is_empty() {
            return Err(PriorityTransitionError::InvalidPoint);
        }
        if !(1..=16).contains(&requested_priority) {
            return Err(PriorityTransitionError::InvalidPriority);
        }

        let point = self.points.entry(point_id.to_owned()).or_default();
        if point.needs_reconciliation {
            return Err(PriorityTransitionError::PointNeedsReconciliation);
        }
        if point.in_flight.is_some() {
            return Err(PriorityTransitionError::PointBusy);
        }

        self.next_token = self
            .next_token
            .checked_add(1)
            .ok_or(PriorityTransitionError::TokenExhausted)?;

        let transition = PriorityTransition {
            token: self.next_token,
            point_id: point_id.to_owned(),
            previous_priority: point.last_write_level,
            requested_priority,
            phase: TransitionPhase::WriteNewSlot,
        };
        point.in_flight = Some(transition.clone());
        Ok(transition)
    }

    /// Call only after WriteProperty ACK and independent verification of the
    /// requested Priority_Array slot. If a previous slot differs, the caller
    /// must now issue BACnet NULL to that previous slot.
    pub fn confirm_new_slot(
        &mut self,
        token: u64,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        let point = self.point_for_token_mut(token)?;
        let transition = point.in_flight.as_mut().expect("token lookup guarantees flight");
        if transition.phase != TransitionPhase::WriteNewSlot {
            return Err(PriorityTransitionError::WrongTransitionPhase);
        }
        if transition
            .previous_priority
            .is_some_and(|old| old != transition.requested_priority)
        {
            transition.phase = TransitionPhase::RelinquishPreviousSlot;
        } else {
            transition.phase = TransitionPhase::Complete;
            point.last_write_level = Some(transition.requested_priority);
            point.in_flight = None;
        }
        Ok(transition_snapshot(point, token))
    }

    /// Call only after the previous slot's BACnet NULL write has been
    /// independently verified in Priority_Array.
    pub fn confirm_previous_relinquished(
        &mut self,
        token: u64,
    ) -> Result<(), PriorityTransitionError> {
        let point = self.point_for_token_mut(token)?;
        let transition = point.in_flight.as_ref().expect("token lookup guarantees flight");
        if transition.phase != TransitionPhase::RelinquishPreviousSlot {
            return Err(PriorityTransitionError::WrongTransitionPhase);
        }
        point.last_write_level = Some(transition.requested_priority);
        point.in_flight = None;
        Ok(())
    }

    /// An uncertain write or relinquish result must not silently advance
    /// lastWriteLevel. Block subsequent writes until Priority_Array is read.
    pub fn mark_uncertain(&mut self, token: u64) -> Result<(), PriorityTransitionError> {
        let point = self.point_for_token_mut(token)?;
        let transition = point.in_flight.as_mut().expect("token lookup guarantees flight");
        transition.phase = TransitionPhase::ReconciliationRequired;
        point.needs_reconciliation = true;
        Ok(())
    }

    /// Reconcile from a fresh, independent Priority_Array observation. The
    /// supplied slot must be the one owned by this AVIC proxy; None means none.
    pub fn reconcile(
        &mut self,
        point_id: &str,
        observed_owned_priority: Option<u8>,
    ) -> Result<(), PriorityTransitionError> {
        if point_id.trim().is_empty() {
            return Err(PriorityTransitionError::InvalidPoint);
        }
        if observed_owned_priority.is_some_and(|priority| !(1..=16).contains(&priority)) {
            return Err(PriorityTransitionError::InvalidPriority);
        }
        let point = self.points.entry(point_id.to_owned()).or_default();
        point.last_write_level = observed_owned_priority;
        point.in_flight = None;
        point.needs_reconciliation = false;
        Ok(())
    }

    pub fn last_write_level(&self, point_id: &str) -> Option<u8> {
        self.points.get(point_id).and_then(|point| point.last_write_level)
    }

    fn point_for_token_mut(
        &mut self,
        token: u64,
    ) -> Result<&mut PointOwnership, PriorityTransitionError> {
        self.points
            .values_mut()
            .find(|point| point.in_flight.as_ref().is_some_and(|flight| flight.token == token))
            .ok_or(PriorityTransitionError::UnknownTransition)
    }
}

fn transition_snapshot(point: &PointOwnership, token: u64) -> PriorityTransition {
    if let Some(transition) = &point.in_flight {
        return transition.clone();
    }
    PriorityTransition {
        token,
        point_id: String::new(),
        previous_priority: None,
        requested_priority: point.last_write_level.unwrap_or(1),
        phase: TransitionPhase::Complete,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_new_slot_before_relinquishing_previous_slot() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.reconcile("ahu.supply", Some(8)).unwrap();

        let started = ownership.begin_write("ahu.supply", 10).unwrap();
        assert_eq!(started.previous_priority, Some(8));
        assert_eq!(started.phase, TransitionPhase::WriteNewSlot);
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(8));

        let next = ownership.confirm_new_slot(started.token).unwrap();
        assert_eq!(next.phase, TransitionPhase::RelinquishPreviousSlot);
        assert_eq!(next.previous_priority, Some(8));
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(8));

        ownership.confirm_previous_relinquished(started.token).unwrap();
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(10));
    }

    #[test]
    fn same_priority_write_does_not_relinquish_its_own_slot() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.reconcile("ahu.supply", Some(8)).unwrap();
        let started = ownership.begin_write("ahu.supply", 8).unwrap();
        let complete = ownership.confirm_new_slot(started.token).unwrap();
        assert_eq!(complete.phase, TransitionPhase::Complete);
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(8));
        assert_eq!(ownership.begin_write("ahu.supply", 9).unwrap().phase, TransitionPhase::WriteNewSlot);
    }

    #[test]
    fn failed_transition_blocks_writes_until_priority_array_reconciliation() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.reconcile("ahu.supply", Some(8)).unwrap();
        let started = ownership.begin_write("ahu.supply", 10).unwrap();
        ownership.confirm_new_slot(started.token).unwrap();
        ownership.mark_uncertain(started.token).unwrap();

        assert_eq!(
            ownership.begin_write("ahu.supply", 11),
            Err(PriorityTransitionError::PointNeedsReconciliation)
        );
        ownership.reconcile("ahu.supply", Some(10)).unwrap();
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(10));
        assert!(ownership.begin_write("ahu.supply", 11).is_ok());
    }

    #[test]
    fn concurrent_commands_for_one_point_are_serialized() {
        let mut ownership = BacnetPriorityOwnership::default();
        let first = ownership.begin_write("ahu.supply", 8).unwrap();
        assert_eq!(
            ownership.begin_write("ahu.supply", 9),
            Err(PriorityTransitionError::PointBusy)
        );
        ownership.confirm_new_slot(first.token).unwrap();
        assert!(ownership.begin_write("ahu.supply", 9).is_ok());
    }

    #[test]
    fn rejects_invalid_priority_and_unknown_tokens() {
        let mut ownership = BacnetPriorityOwnership::default();
        assert_eq!(
            ownership.begin_write("ahu.supply", 17),
            Err(PriorityTransitionError::InvalidPriority)
        );
        assert_eq!(
            ownership.confirm_new_slot(77),
            Err(PriorityTransitionError::UnknownTransition)
        );
    }
}

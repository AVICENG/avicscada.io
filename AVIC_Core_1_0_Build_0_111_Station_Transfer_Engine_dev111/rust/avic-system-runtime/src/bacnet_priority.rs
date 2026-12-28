//! Durable Niagara-style BACnet lastWriteLevel ownership transitions.
//!
//! The Station owns this state. A transition is persisted before protocol I/O;
//! after an ambiguous result or restart, writes remain blocked until the
//! previous and requested Priority_Array slots have been independently read.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PriorityTransitionError {
    InvalidPoint,
    InvalidPriority,
    PriorityNotOwned,
    InvalidSlotObservation,
    PointBusy,
    PointNeedsReconciliation,
    UnknownTransition,
    WrongTransitionPhase,
    PriorityArrayIncomplete,
    PriorityArrayAmbiguous,
    TokenExhausted,
    RuntimeNotRunning,
    PersistenceUnavailable,
    PersistenceFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TransitionPhase {
    WriteNewSlot,
    RelinquishPreviousSlot,
    Complete,
    ReconciliationRequired,
}

/// Typed command value stored in the Station journal so a restart can prove
/// which Priority_Array slot contains the command that AVIC actually issued.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BacnetPriorityWriteValue {
    pub kind: String,
    pub value: Value,
}

impl BacnetPriorityWriteValue {
    pub fn matches_slot(&self, slot: &Value) -> bool {
        let slot_kind = slot.get("value_type").and_then(Value::as_str);
        let slot_value = slot.get("value");
        match self.kind.as_str() {
            "real" => match (self.value.as_f64(), slot_value.and_then(Value::as_f64)) {
                (Some(requested), Some(observed)) => {
                    let requested_wire = requested as f32;
                    let observed_wire = observed as f32;
                    slot_kind == Some("real")
                        && requested.is_finite()
                        && observed.is_finite()
                        && requested_wire.is_finite()
                        && observed_wire.is_finite()
                        && requested_wire.to_bits() == observed_wire.to_bits()
                }
                _ => false,
            },
            "boolean" => {
                slot_kind == Some("boolean")
                    && self.value.as_bool().is_some()
                    && self.value == *slot_value.unwrap_or(&Value::Null)
            }
            "signed" => {
                slot_kind == Some("signed")
                    && self.value.as_i64().is_some()
                    && self.value.as_i64() == slot_value.and_then(Value::as_i64)
            }
            "unsigned" => {
                slot_kind == Some("unsigned")
                    && self.value.as_u64().is_some()
                    && self.value.as_u64() == slot_value.and_then(Value::as_u64)
            }
            "enumerated" => {
                slot_kind == Some("enumerated")
                    && self.value.as_u64().is_some()
                    && self.value.as_u64() == slot_value.and_then(Value::as_u64)
            }
            "null" => Self::is_null_slot(slot),
            _ => false,
        }
    }

    pub fn is_null_slot(slot: &Value) -> bool {
        slot.get("value_type").and_then(Value::as_str) == Some("null")
            && slot.get("value").is_some_and(Value::is_null)
    }
}

/// One-based BACnet Priority_Array slot observation. The value is the typed
/// application value returned by an independent ReadProperty(87, index).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrioritySlotObservation {
    pub priority: u8,
    pub typed_value: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PriorityOperation {
    #[default]
    Write,
    Relinquish,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PriorityTransition {
    pub token: u64,
    #[serde(default)]
    pub command_id: String,
    pub point_id: String,
    pub previous_priority: Option<u8>,
    pub requested_priority: u8,
    #[serde(default)]
    pub requested_value: BacnetPriorityWriteValue,
    #[serde(default)]
    pub operation: PriorityOperation,
    pub phase: TransitionPhase,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PointOwnership {
    last_write_level: Option<u8>,
    #[serde(default)]
    last_write_value: Option<BacnetPriorityWriteValue>,
    in_flight: Option<PriorityTransition>,
    needs_reconciliation: bool,
}

/// Serializes Niagara-style lastWriteLevel transitions per canonical Point ID.
/// Callers must pass LEASE/ARB/VALID admission before beginning a transition.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct BacnetPriorityOwnership {
    points: BTreeMap<String, PointOwnership>,
    next_token: u64,
}

impl BacnetPriorityOwnership {
    pub fn begin_write(
        &mut self,
        point_id: &str,
        command_id: &str,
        requested_priority: u8,
        requested_value: BacnetPriorityWriteValue,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        if point_id.trim().is_empty() {
            return Err(PriorityTransitionError::InvalidPoint);
        }
        if command_id.trim().is_empty() || command_id.len() > 256 {
            return Err(PriorityTransitionError::InvalidPoint);
        }
        if !(1..=16).contains(&requested_priority) {
            return Err(PriorityTransitionError::InvalidPriority);
        }
        if !matches!(
            requested_value.kind.as_str(),
            "real" | "boolean" | "signed" | "unsigned" | "enumerated"
        ) {
            return Err(PriorityTransitionError::InvalidSlotObservation);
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
            command_id: command_id.to_owned(),
            point_id: point_id.to_owned(),
            previous_priority: point.last_write_level,
            requested_priority,
            requested_value,
            operation: PriorityOperation::Write,
            phase: TransitionPhase::WriteNewSlot,
        };
        point.in_flight = Some(transition.clone());
        Ok(transition)
    }

    /// Begin a user-requested relinquish, restricted to the currently owned
    /// lastWriteLevel. The caller still performs normal admission and reservation.
    pub fn begin_relinquish(
        &mut self,
        point_id: &str,
        command_id: &str,
        priority: u8,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        if point_id.trim().is_empty() {
            return Err(PriorityTransitionError::InvalidPoint);
        }
        if command_id.trim().is_empty() || command_id.len() > 256 {
            return Err(PriorityTransitionError::InvalidPoint);
        }
        if !(1..=16).contains(&priority) {
            return Err(PriorityTransitionError::InvalidPriority);
        }
        let point = self
            .points
            .get_mut(point_id)
            .ok_or(PriorityTransitionError::InvalidPoint)?;
        if point.needs_reconciliation {
            return Err(PriorityTransitionError::PointNeedsReconciliation);
        }
        if point.in_flight.is_some() {
            return Err(PriorityTransitionError::PointBusy);
        }
        if point.last_write_level != Some(priority) || point.last_write_value.is_none() {
            return Err(PriorityTransitionError::PriorityNotOwned);
        }
        self.next_token = self
            .next_token
            .checked_add(1)
            .ok_or(PriorityTransitionError::TokenExhausted)?;
        let transition = PriorityTransition {
            token: self.next_token,
            command_id: command_id.to_owned(),
            point_id: point_id.to_owned(),
            previous_priority: Some(priority),
            requested_priority: priority,
            requested_value: BacnetPriorityWriteValue {
                kind: "null".to_owned(),
                value: Value::Null,
            },
            operation: PriorityOperation::Relinquish,
            phase: TransitionPhase::RelinquishPreviousSlot,
        };
        point.in_flight = Some(transition.clone());
        Ok(transition)
    }
    /// Call only after WriteProperty ACK and independent verification of the
    /// requested Priority_Array slot. A different old slot must be relinquished.
    pub fn confirm_new_slot(
        &mut self,
        token: u64,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        let point = self.point_for_token_mut(token)?;
        let mut transition = point
            .in_flight
            .clone()
            .ok_or(PriorityTransitionError::UnknownTransition)?;
        if transition.operation != PriorityOperation::Write
            || transition.phase != TransitionPhase::WriteNewSlot
        {
            return Err(PriorityTransitionError::WrongTransitionPhase);
        }
        if transition
            .previous_priority
            .is_some_and(|old| old != transition.requested_priority)
        {
            transition.phase = TransitionPhase::RelinquishPreviousSlot;
            point.in_flight = Some(transition.clone());
        } else {
            transition.phase = TransitionPhase::Complete;
            point.last_write_level = Some(transition.requested_priority);
            point.last_write_value = Some(transition.requested_value.clone());
            point.in_flight = None;
        }
        Ok(transition)
    }

    /// Call only after the previous slot's BACnet NULL write has been
    /// independently verified in Priority_Array.
    pub fn confirm_previous_relinquished(
        &mut self,
        token: u64,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        let point = self.point_for_token_mut(token)?;
        let mut transition = point
            .in_flight
            .clone()
            .ok_or(PriorityTransitionError::UnknownTransition)?;
        if transition.phase != TransitionPhase::RelinquishPreviousSlot {
            return Err(PriorityTransitionError::WrongTransitionPhase);
        }
        transition.phase = TransitionPhase::Complete;
        if transition.operation == PriorityOperation::Relinquish {
            point.last_write_level = None;
            point.last_write_value = None;
        } else {
            point.last_write_level = Some(transition.requested_priority);
            point.last_write_value = Some(transition.requested_value.clone());
        }
        point.in_flight = None;
        point.needs_reconciliation = false;
        Ok(transition)
    }

    /// An uncertain write or relinquish result blocks further writes until
    /// the exact old/new slots are independently inspected.
    pub fn mark_uncertain(
        &mut self,
        token: u64,
    ) -> Result<PriorityTransition, PriorityTransitionError> {
        let point = self.point_for_token_mut(token)?;
        let mut transition = point
            .in_flight
            .clone()
            .ok_or(PriorityTransitionError::UnknownTransition)?;
        transition.phase = TransitionPhase::ReconciliationRequired;
        point.in_flight = Some(transition.clone());
        point.needs_reconciliation = true;
        Ok(transition)
    }

    pub fn pending_transition(&self, point_id: &str) -> Option<PriorityTransition> {
        self.points
            .get(point_id)
            .and_then(|point| point.in_flight.clone())
    }

    /// Resolve an interrupted transition using fresh, independent reads of
    /// the exact previous/requested Priority_Array slots. If the new slot is
    /// present and the previous slot still contains AVIC's previous value,
    /// return the transition in RelinquishPreviousSlot so Host Control can
    /// issue the missing BACnet NULL command under normal admission.
    pub fn reconcile_from_slots(
        &mut self,
        point_id: &str,
        observations: &[PrioritySlotObservation],
    ) -> Result<Option<PriorityTransition>, PriorityTransitionError> {
        if point_id.trim().is_empty() {
            return Err(PriorityTransitionError::InvalidPoint);
        }
        let point = self
            .points
            .get_mut(point_id)
            .ok_or(PriorityTransitionError::UnknownTransition)?;
        let transition = point
            .in_flight
            .clone()
            .ok_or(PriorityTransitionError::UnknownTransition)?;

        let mut seen = BTreeSet::new();
        for observation in observations {
            if !(1..=16).contains(&observation.priority)
                || !observation.typed_value.is_object()
                || !seen.insert(observation.priority)
            {
                return Err(PriorityTransitionError::InvalidSlotObservation);
            }
        }

        let requested_slot = observations
            .iter()
            .find(|slot| slot.priority == transition.requested_priority)
            .ok_or(PriorityTransitionError::PriorityArrayIncomplete)?;
        let previous_slot = match transition.previous_priority {
            Some(priority) if priority != transition.requested_priority => Some(
                observations
                    .iter()
                    .find(|slot| slot.priority == priority)
                    .ok_or(PriorityTransitionError::PriorityArrayIncomplete)?,
            ),
            _ => None,
        };

        if transition.operation == PriorityOperation::Relinquish {
            if BacnetPriorityWriteValue::is_null_slot(&requested_slot.typed_value) {
                point.last_write_level = None;
                point.last_write_value = None;
                point.in_flight = None;
                point.needs_reconciliation = false;
                return Ok(None);
            }
            if point
                .last_write_value
                .as_ref()
                .is_some_and(|value| value.matches_slot(&requested_slot.typed_value))
            {
                let mut release = transition;
                release.phase = TransitionPhase::RelinquishPreviousSlot;
                point.in_flight = Some(release.clone());
                point.needs_reconciliation = false;
                return Ok(Some(release));
            }
            return Err(PriorityTransitionError::PriorityArrayAmbiguous);
        }

        let new_matches = transition
            .requested_value
            .matches_slot(&requested_slot.typed_value);
        let old_matches = previous_slot.is_some_and(|slot| {
            point
                .last_write_value
                .as_ref()
                .is_some_and(|value| value.matches_slot(&slot.typed_value))
        });

        // When the requested priority is already AVIC's lastWriteLevel, the
        // old and new slot are the same Priority_Array element. If recovery
        // observes the previous value there, the attempted replacement did
        // not take effect; retain ownership and clear the interrupted flight.
        let same_slot_still_has_previous_value = transition.previous_priority
            == Some(transition.requested_priority)
            && point
                .last_write_value
                .as_ref()
                .is_some_and(|value| value.matches_slot(&requested_slot.typed_value));
        if !new_matches && same_slot_still_has_previous_value {
            point.last_write_level = transition.previous_priority;
            point.in_flight = None;
            point.needs_reconciliation = false;
            return Ok(None);
        }
        let old_is_null = previous_slot
            .is_none_or(|slot| BacnetPriorityWriteValue::is_null_slot(&slot.typed_value));
        let new_is_null = BacnetPriorityWriteValue::is_null_slot(&requested_slot.typed_value);

        if new_matches {
            if previous_slot.is_none() || old_is_null {
                point.last_write_level = Some(transition.requested_priority);
                point.last_write_value = Some(transition.requested_value.clone());
                point.in_flight = None;
                point.needs_reconciliation = false;
                return Ok(None);
            }
            if old_matches {
                let mut release = transition;
                release.phase = TransitionPhase::RelinquishPreviousSlot;
                point.in_flight = Some(release.clone());
                point.needs_reconciliation = false;
                return Ok(Some(release));
            }
            return Err(PriorityTransitionError::PriorityArrayAmbiguous);
        }

        if old_matches {
            let previous_priority = transition
                .previous_priority
                .ok_or(PriorityTransitionError::PriorityArrayAmbiguous)?;
            point.last_write_level = Some(previous_priority);
            point.in_flight = None;
            point.needs_reconciliation = false;
            return Ok(None);
        }

        if new_is_null && old_is_null {
            point.last_write_level = None;
            point.last_write_value = None;
            point.in_flight = None;
            point.needs_reconciliation = false;
            return Ok(None);
        }

        Err(PriorityTransitionError::PriorityArrayAmbiguous)
    }

    pub fn last_write_level(&self, point_id: &str) -> Option<u8> {
        self.points
            .get(point_id)
            .and_then(|point| point.last_write_level)
    }

    /// The confirmed lastWriteValue is exposed only after independent
    /// Priority_Array verification and is cleared after verified relinquish.
    pub fn last_write_value(&self, point_id: &str) -> Option<BacnetPriorityWriteValue> {
        self.points
            .get(point_id)
            .and_then(|point| point.last_write_value.clone())
    }

    /// A process restart makes every persisted in-flight protocol transition
    /// ambiguous. Preserve lastWriteLevel/value and require fresh slot reads.
    pub fn require_reconciliation_after_restart(&mut self) {
        for point in self.points.values_mut() {
            if let Some(transition) = point.in_flight.as_mut() {
                transition.phase = TransitionPhase::ReconciliationRequired;
                point.needs_reconciliation = true;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn seed_owned_level_for_test(
        &mut self,
        point_id: &str,
        priority: u8,
        value: BacnetPriorityWriteValue,
    ) {
        let point = self.points.entry(point_id.to_owned()).or_default();
        point.last_write_level = Some(priority);
        point.last_write_value = Some(value);
    }

    fn point_for_token_mut(
        &mut self,
        token: u64,
    ) -> Result<&mut PointOwnership, PriorityTransitionError> {
        self.points
            .values_mut()
            .find(|point| {
                point
                    .in_flight
                    .as_ref()
                    .is_some_and(|flight| flight.token == token)
            })
            .ok_or(PriorityTransitionError::UnknownTransition)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write_value(kind: &str, value: Value) -> BacnetPriorityWriteValue {
        BacnetPriorityWriteValue {
            kind: kind.to_owned(),
            value,
        }
    }

    fn slot(kind: &str, value: Value) -> Value {
        json!({"value_type": kind, "value": value})
    }

    fn observed(priority: u8, kind: &str, value: Value) -> PrioritySlotObservation {
        PrioritySlotObservation {
            priority,
            typed_value: slot(kind, value),
        }
    }

    #[test]
    fn writes_new_slot_before_relinquishing_previous_slot() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.seed_owned_level_for_test("ahu.supply", 8, write_value("real", json!(20.0)));

        let started = ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                10,
                write_value("real", json!(27.5)),
            )
            .unwrap();
        assert_eq!(started.command_id, "test-command");
        assert_eq!(started.previous_priority, Some(8));
        assert_eq!(started.phase, TransitionPhase::WriteNewSlot);
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(8));

        let next = ownership.confirm_new_slot(started.token).unwrap();
        assert_eq!(next.phase, TransitionPhase::RelinquishPreviousSlot);
        assert_eq!(next.previous_priority, Some(8));
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(8));

        let completed = ownership
            .confirm_previous_relinquished(started.token)
            .unwrap();
        assert_eq!(completed.token, started.token);
        assert_eq!(completed.point_id, "ahu.supply");
        assert_eq!(completed.previous_priority, Some(8));
        assert_eq!(completed.requested_priority, 10);
        assert_eq!(completed.phase, TransitionPhase::Complete);
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(10));
        assert_eq!(
            ownership.last_write_value("ahu.supply"),
            Some(write_value("real", json!(27.5)))
        );
    }

    #[test]
    fn same_priority_write_does_not_relinquish_its_own_slot() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.seed_owned_level_for_test("ahu.supply", 8, write_value("real", json!(20.0)));
        let started = ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                8,
                write_value("real", json!(21.0)),
            )
            .unwrap();
        let complete = ownership.confirm_new_slot(started.token).unwrap();
        assert_eq!(complete.phase, TransitionPhase::Complete);
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(8));
        assert_eq!(
            ownership.last_write_value("ahu.supply"),
            Some(write_value("real", json!(21.0)))
        );
        assert_eq!(
            ownership
                .begin_write(
                    "ahu.supply",
                    "test-command",
                    9,
                    write_value("real", json!(22.0)),
                )
                .unwrap()
                .phase,
            TransitionPhase::WriteNewSlot
        );
    }

    #[test]
    fn recovery_finishes_new_slot_and_requests_previous_relinquish() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.seed_owned_level_for_test("ahu.supply", 8, write_value("real", json!(20.0)));
        let started = ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                10,
                write_value("real", json!(27.5)),
            )
            .unwrap();
        ownership.mark_uncertain(started.token).unwrap();
        ownership.require_reconciliation_after_restart();

        let release = ownership
            .reconcile_from_slots(
                "ahu.supply",
                &[
                    observed(8, "real", json!(20.0)),
                    observed(10, "real", json!(27.5)),
                ],
            )
            .unwrap()
            .unwrap();
        assert_eq!(release.token, started.token);
        assert_eq!(release.phase, TransitionPhase::RelinquishPreviousSlot);
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(8));

        ownership
            .confirm_previous_relinquished(started.token)
            .unwrap();
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(10));
    }

    #[test]
    fn recovery_keeps_previous_slot_when_new_write_never_reached_device() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.seed_owned_level_for_test("ahu.supply", 8, write_value("real", json!(20.0)));
        let started = ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                10,
                write_value("real", json!(27.5)),
            )
            .unwrap();
        ownership.mark_uncertain(started.token).unwrap();

        assert!(ownership
            .reconcile_from_slots(
                "ahu.supply",
                &[
                    observed(8, "real", json!(20.0)),
                    observed(10, "null", Value::Null),
                ],
            )
            .unwrap()
            .is_none());
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(8));
        assert!(ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                11,
                write_value("real", json!(30.0)),
            )
            .is_ok());
    }

    #[test]
    fn recovery_clears_ownership_when_both_transition_slots_are_null() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.seed_owned_level_for_test("ahu.supply", 8, write_value("real", json!(20.0)));
        let started = ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                10,
                write_value("real", json!(27.5)),
            )
            .unwrap();
        ownership.mark_uncertain(started.token).unwrap();

        ownership
            .reconcile_from_slots(
                "ahu.supply",
                &[
                    observed(8, "null", Value::Null),
                    observed(10, "null", Value::Null),
                ],
            )
            .unwrap();
        assert_eq!(ownership.last_write_level("ahu.supply"), None);
        assert_eq!(ownership.last_write_value("ahu.supply"), None);
    }

    #[test]
    fn ambiguous_slot_values_keep_point_blocked() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.seed_owned_level_for_test("ahu.supply", 8, write_value("real", json!(20.0)));
        let started = ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                10,
                write_value("real", json!(27.5)),
            )
            .unwrap();
        ownership.mark_uncertain(started.token).unwrap();

        assert_eq!(
            ownership.reconcile_from_slots(
                "ahu.supply",
                &[
                    observed(8, "real", json!(19.0)),
                    observed(10, "real", json!(26.0)),
                ],
            ),
            Err(PriorityTransitionError::PriorityArrayAmbiguous)
        );
        assert_eq!(
            ownership.begin_write(
                "ahu.supply",
                "test-command",
                11,
                write_value("real", json!(30.0))
            ),
            Err(PriorityTransitionError::PointNeedsReconciliation)
        );
    }

    #[test]
    fn restart_requires_slot_reconciliation_before_any_new_write() {
        let mut ownership = BacnetPriorityOwnership::default();
        let transition = ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                10,
                write_value("real", json!(27.5)),
            )
            .unwrap();
        ownership.require_reconciliation_after_restart();

        assert_eq!(
            ownership.begin_write(
                "ahu.supply",
                "test-command",
                11,
                write_value("real", json!(30.0))
            ),
            Err(PriorityTransitionError::PointNeedsReconciliation)
        );
        let recovered = ownership.pending_transition("ahu.supply").unwrap();
        assert_eq!(recovered.token, transition.token);
        assert_eq!(recovered.phase, TransitionPhase::ReconciliationRequired);
    }

    #[test]
    fn concurrent_commands_for_one_point_are_serialized() {
        let mut ownership = BacnetPriorityOwnership::default();
        let first = ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                8,
                write_value("real", json!(20.0)),
            )
            .unwrap();
        assert_eq!(
            ownership.begin_write(
                "ahu.supply",
                "test-command",
                9,
                write_value("real", json!(21.0))
            ),
            Err(PriorityTransitionError::PointBusy)
        );
        ownership.confirm_new_slot(first.token).unwrap();
        assert!(ownership
            .begin_write(
                "ahu.supply",
                "test-command",
                9,
                write_value("real", json!(21.0)),
            )
            .is_ok());
    }

    #[test]
    fn manual_relinquish_is_limited_to_station_owned_level_and_clears_it() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.seed_owned_level_for_test("ahu.supply", 8, write_value("real", json!(20.0)));
        assert_eq!(
            ownership.begin_relinquish("ahu.supply", "test-command", 10),
            Err(PriorityTransitionError::PriorityNotOwned)
        );
        let started = ownership
            .begin_relinquish("ahu.supply", "test-command", 8)
            .unwrap();
        assert_eq!(started.operation, PriorityOperation::Relinquish);
        ownership
            .confirm_previous_relinquished(started.token)
            .unwrap();
        assert_eq!(ownership.last_write_level("ahu.supply"), None);
    }

    #[test]
    fn interrupted_manual_relinquish_recovers_from_slot_readback() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.seed_owned_level_for_test("ahu.supply", 8, write_value("real", json!(20.0)));
        let started = ownership
            .begin_relinquish("ahu.supply", "test-command", 8)
            .unwrap();
        ownership.mark_uncertain(started.token).unwrap();
        let release = ownership
            .reconcile_from_slots("ahu.supply", &[observed(8, "real", json!(20.0))])
            .unwrap()
            .unwrap();
        assert_eq!(release.operation, PriorityOperation::Relinquish);
        ownership
            .confirm_previous_relinquished(release.token)
            .unwrap();
        assert_eq!(ownership.last_write_level("ahu.supply"), None);
    }

    #[test]
    fn priority_wal_defaults_new_fields_when_recovering_older_snapshots() {
        let recovered: BacnetPriorityOwnership = serde_json::from_value(json!({
            "points": {
                "ahu.supply": {
                    "last_write_level": 8,
                    "in_flight": null,
                    "needs_reconciliation": false
                }
            },
            "next_token": 4
        }))
        .unwrap();
        assert_eq!(recovered.last_write_level("ahu.supply"), Some(8));

        let mut interrupted_old_snapshot: BacnetPriorityOwnership = serde_json::from_value(json!({
            "points": {
                "ahu.supply": {
                    "last_write_level": 8,
                    "in_flight": {
                        "token": 5,
                        "point_id": "ahu.supply",
                        "previous_priority": 8,
                        "requested_priority": 10,
                        "phase": "WriteNewSlot"
                    },
                    "needs_reconciliation": false
                }
            },
            "next_token": 5
        }))
        .unwrap();
        interrupted_old_snapshot.require_reconciliation_after_restart();
        let pending = interrupted_old_snapshot
            .pending_transition("ahu.supply")
            .unwrap();
        assert_eq!(pending.phase, TransitionPhase::ReconciliationRequired);
        assert!(pending.requested_value.kind.is_empty());
    }

    #[test]
    fn interrupted_same_priority_write_keeps_previous_owned_value_when_replacement_never_landed() {
        let mut ownership = BacnetPriorityOwnership::default();
        ownership.seed_owned_level_for_test("ahu.supply", 8, write_value("real", json!(20.0)));

        let started = ownership
            .begin_write(
                "ahu.supply",
                "same-priority-replacement",
                8,
                write_value("real", json!(27.5)),
            )
            .unwrap();
        ownership.mark_uncertain(started.token).unwrap();

        assert_eq!(
            ownership
                .reconcile_from_slots("ahu.supply", &[observed(8, "real", json!(20.0))])
                .unwrap(),
            None
        );
        assert_eq!(ownership.last_write_level("ahu.supply"), Some(8));
        assert!(ownership.pending_transition("ahu.supply").is_none());

        // The point is usable again, and the recovered old ownership remains
        // the predecessor of the next replacement.
        let next = ownership
            .begin_write(
                "ahu.supply",
                "next-replacement",
                10,
                write_value("real", json!(30.0)),
            )
            .unwrap();
        assert_eq!(next.previous_priority, Some(8));
    }

    #[test]
    fn real_slot_matching_rejects_values_outside_finite_bacnet_real_range() {
        let too_large = json!(f64::MAX);
        assert!(!write_value("real", too_large.clone()).matches_slot(&slot("real", too_large)));
        assert!(!write_value("real", json!(1.0)).matches_slot(&slot("real", json!(f64::MAX))));
    }

    #[test]
    fn typed_slot_matching_obeys_bacnet_wire_types() {
        assert!(write_value("real", json!(27.5000001)).matches_slot(&slot("real", json!(27.5))));
        assert!(write_value("boolean", json!(true)).matches_slot(&slot("boolean", json!(true))));
        assert!(write_value("enumerated", json!(3)).matches_slot(&slot("enumerated", json!(3))));
        assert!(write_value("signed", json!(-2)).matches_slot(&slot("signed", json!(-2))));
        assert!(write_value("null", Value::Null).matches_slot(&slot("null", Value::Null)));
        assert!(!write_value("real", json!(27.5)).matches_slot(&slot("enumerated", json!(27))));
    }

    #[test]
    fn rejects_invalid_priority_and_unknown_tokens() {
        let mut ownership = BacnetPriorityOwnership::default();
        assert_eq!(
            ownership.begin_write(
                "ahu.supply",
                "test-command",
                17,
                write_value("real", json!(1.0))
            ),
            Err(PriorityTransitionError::InvalidPriority)
        );
        assert_eq!(
            ownership.confirm_new_slot(77),
            Err(PriorityTransitionError::UnknownTransition)
        );
    }
}

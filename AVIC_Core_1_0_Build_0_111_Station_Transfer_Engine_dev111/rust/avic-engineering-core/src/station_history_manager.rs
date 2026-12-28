//! Station History Manager: authoritative identity catalog for BACnet TrendLog
//! bindings. The catalog is serializable and generation-scoped; persistence is
//! owned by the caller's Station transaction store, never by the BACnet C worker.

use crate::bacnet_server_resources::BacnetHistoryBinding;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const STATION_HISTORY_SCHEMA_VERSION: u16 = 1;
pub const STATION_HISTORY_MAX_ENTRIES: usize = 100_000;

fn valid_history_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationHistoryDescriptor {
    pub history_id: String,
    pub point_id: String,
    pub generation: u64,
    pub revision: u64,
    pub enabled: bool,
}

impl StationHistoryDescriptor {
    pub fn validate(&self) -> Result<(), StationHistoryError> {
        if !valid_history_id(&self.history_id) || !valid_history_id(&self.point_id) {
            return Err(StationHistoryError::InvalidIdentity);
        }
        if self.generation == 0 || self.revision == 0 {
            return Err(StationHistoryError::InvalidRevision);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationHistoryManager {
    pub schema_version: u16,
    pub station_id: String,
    pub generation: u64,
    histories: BTreeMap<String, StationHistoryDescriptor>,
    #[serde(default)]
    trend_log_bindings: BTreeMap<u64, BTreeSet<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StationHistoryError {
    InvalidIdentity,
    InvalidRevision,
    GenerationMismatch,
    DuplicateHistory,
    HistoryNotFound,
    HistoryDisabled,
    TooManyHistories,
    RevisionConflict,
    CounterOverflow,
    HistoryInUse,
    AmbiguousPointHistory,
    DuplicateTrendLog,
}

impl StationHistoryManager {
    pub fn new(
        station_id: impl Into<String>,
        generation: u64,
    ) -> Result<Self, StationHistoryError> {
        let station_id = station_id.into();
        if !valid_history_id(&station_id) || generation == 0 {
            return Err(StationHistoryError::InvalidIdentity);
        }
        Ok(Self {
            schema_version: STATION_HISTORY_SCHEMA_VERSION,
            station_id,
            generation,
            histories: BTreeMap::new(),
            trend_log_bindings: BTreeMap::new(),
        })
    }

    pub fn histories(&self) -> &BTreeMap<String, StationHistoryDescriptor> {
        &self.histories
    }

    /// Advance the catalog with the owning Station generation in the same
    /// manifest transaction. All descriptor generations move together; no
    /// history identity is recreated and no stale binding remains valid.
    pub fn advance_generation(
        &mut self,
        expected_generation: u64,
        next_generation: u64,
    ) -> Result<(), StationHistoryError> {
        if self.generation != expected_generation || next_generation <= expected_generation {
            return Err(StationHistoryError::GenerationMismatch);
        }
        for history in self.histories.values_mut() {
            if history.generation != expected_generation {
                return Err(StationHistoryError::GenerationMismatch);
            }
            history.generation = next_generation;
        }
        self.generation = next_generation;
        Ok(())
    }

    /// Register a real Station History identity. Re-registering an existing
    /// identity is rejected; callers must use update with revision CAS.
    pub fn register(
        &mut self,
        descriptor: StationHistoryDescriptor,
    ) -> Result<(), StationHistoryError> {
        descriptor.validate()?;
        if descriptor.generation != self.generation {
            return Err(StationHistoryError::GenerationMismatch);
        }
        if self.histories.len() >= STATION_HISTORY_MAX_ENTRIES {
            return Err(StationHistoryError::TooManyHistories);
        }
        if self.histories.contains_key(&descriptor.history_id) {
            return Err(StationHistoryError::DuplicateHistory);
        }
        self.histories
            .insert(descriptor.history_id.clone(), descriptor);
        Ok(())
    }

    pub fn update_enabled(
        &mut self,
        history_id: &str,
        expected_revision: u64,
        enabled: bool,
    ) -> Result<u64, StationHistoryError> {
        if !enabled
            && self
                .trend_log_bindings
                .values()
                .any(|ids| ids.contains(history_id))
        {
            return Err(StationHistoryError::HistoryInUse);
        }
        let history = self
            .histories
            .get_mut(history_id)
            .ok_or(StationHistoryError::HistoryNotFound)?;
        if history.revision != expected_revision {
            return Err(StationHistoryError::RevisionConflict);
        }
        history.revision = history
            .revision
            .checked_add(1)
            .ok_or(StationHistoryError::CounterOverflow)?;
        history.enabled = enabled;
        Ok(history.revision)
    }

    pub fn remove(
        &mut self,
        history_id: &str,
        expected_revision: u64,
    ) -> Result<StationHistoryDescriptor, StationHistoryError> {
        let history = self
            .histories
            .get(history_id)
            .ok_or(StationHistoryError::HistoryNotFound)?;
        if history.revision != expected_revision {
            return Err(StationHistoryError::RevisionConflict);
        }
        if self
            .trend_log_bindings
            .values()
            .any(|ids| ids.contains(history_id))
        {
            return Err(StationHistoryError::HistoryInUse);
        }
        self.histories
            .remove(history_id)
            .ok_or(StationHistoryError::HistoryNotFound)
    }

    /// Resolve only identities that exist in this exact Station generation.
    /// The returned bindings are safe to put into a TrendLog Creator descriptor.
    /// Resolve the unique enabled History attached to a Station Point.
    /// A TrendLog cannot silently choose between multiple histories on one point.
    pub fn resolve_point_history(
        &self,
        point_id: &str,
    ) -> Result<BacnetHistoryBinding, StationHistoryError> {
        if !valid_history_id(point_id) {
            return Err(StationHistoryError::InvalidIdentity);
        }
        let mut matches = self
            .histories
            .values()
            .filter(|history| history.point_id == point_id && history.enabled);
        let history = matches.next().ok_or(StationHistoryError::HistoryNotFound)?;
        if matches.next().is_some() {
            return Err(StationHistoryError::AmbiguousPointHistory);
        }
        let bindings = self.resolve_bindings(std::slice::from_ref(&history.history_id))?;
        bindings
            .into_iter()
            .next()
            .ok_or(StationHistoryError::HistoryNotFound)
    }

    pub fn resolve_bindings(
        &self,
        history_ids: &[String],
    ) -> Result<Vec<BacnetHistoryBinding>, StationHistoryError> {
        if history_ids.is_empty() || history_ids.len() > 256 {
            return Err(StationHistoryError::TooManyHistories);
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut bindings = Vec::with_capacity(history_ids.len());
        for id in history_ids {
            if !seen.insert(id) {
                return Err(StationHistoryError::DuplicateHistory);
            }
            let history = self
                .histories
                .get(id)
                .ok_or(StationHistoryError::HistoryNotFound)?;
            if !history.enabled {
                return Err(StationHistoryError::HistoryDisabled);
            }
            if history.generation != self.generation {
                return Err(StationHistoryError::GenerationMismatch);
            }
            bindings.push(BacnetHistoryBinding {
                station_id: self.station_id.clone(),
                history_id: history.history_id.clone(),
                generation: self.generation,
            });
        }
        Ok(bindings)
    }

    /// Register the dependency edge from one BACnet TrendLog object to
    /// existing Station History identities. This prevents deleting a History
    /// while an exported log still refers to it.
    fn trend_log_key(
        device_instance: u32,
        object_instance: u32,
    ) -> Result<u64, StationHistoryError> {
        if device_instance > 4_194_303 || object_instance > 4_194_302 {
            return Err(StationHistoryError::InvalidIdentity);
        }
        Ok((u64::from(device_instance) << 22) | u64::from(object_instance))
    }

    pub fn attach_trend_log(
        &mut self,
        device_instance: u32,
        object_instance: u32,
        history_ids: &[String],
    ) -> Result<Vec<BacnetHistoryBinding>, StationHistoryError> {
        let key = Self::trend_log_key(device_instance, object_instance)?;
        if self.trend_log_bindings.contains_key(&key) {
            return Err(StationHistoryError::DuplicateTrendLog);
        }
        let bindings = self.resolve_bindings(history_ids)?;
        self.trend_log_bindings
            .insert(key, history_ids.iter().cloned().collect());
        Ok(bindings)
    }

    pub fn detach_trend_log(
        &mut self,
        device_instance: u32,
        object_instance: u32,
    ) -> Result<(), StationHistoryError> {
        let key = Self::trend_log_key(device_instance, object_instance)?;
        self.trend_log_bindings
            .remove(&key)
            .map(|_| ())
            .ok_or(StationHistoryError::HistoryNotFound)
    }

    /// Rebuild the dependency index from the canonical Station TrendLog
    /// projection. This is called inside the same Station lifecycle commit;
    /// it removes stale edges and rejects any TrendLog that points at a
    /// missing, disabled, or foreign-generation History.
    pub fn synchronize_trend_logs(
        &mut self,
        trend_logs: &[(u32, u32, Vec<String>)],
    ) -> Result<(), StationHistoryError> {
        let mut next = BTreeMap::new();
        for (device_instance, object_instance, history_ids) in trend_logs {
            let key = Self::trend_log_key(*device_instance, *object_instance)?;
            if next.contains_key(&key) {
                return Err(StationHistoryError::DuplicateTrendLog);
            }
            self.resolve_bindings(history_ids)?;
            next.insert(key, history_ids.iter().cloned().collect());
        }
        self.trend_log_bindings = next;
        Ok(())
    }

    pub fn validate_bindings(
        &self,
        bindings: &[BacnetHistoryBinding],
    ) -> Result<(), StationHistoryError> {
        if bindings.is_empty() || bindings.len() > 256 {
            return Err(StationHistoryError::TooManyHistories);
        }
        let mut seen = std::collections::BTreeSet::new();
        for binding in bindings {
            if binding.station_id != self.station_id || binding.generation != self.generation {
                return Err(StationHistoryError::GenerationMismatch);
            }
            if !seen.insert(binding.history_id.as_str()) {
                return Err(StationHistoryError::DuplicateHistory);
            }
            let history = self
                .histories
                .get(&binding.history_id)
                .ok_or(StationHistoryError::HistoryNotFound)?;
            if !history.enabled {
                return Err(StationHistoryError::HistoryDisabled);
            }
            if history.generation != binding.generation {
                return Err(StationHistoryError::GenerationMismatch);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> StationHistoryManager {
        let mut manager = StationHistoryManager::new("station-a", 7).unwrap();
        manager
            .register(StationHistoryDescriptor {
                history_id: "history-a".into(),
                point_id: "point-a".into(),
                generation: 7,
                revision: 1,
                enabled: true,
            })
            .unwrap();
        manager
    }

    #[test]
    fn resolves_only_registered_enabled_histories_in_current_generation() {
        let manager = manager();
        let bindings = manager.resolve_bindings(&["history-a".into()]).unwrap();
        assert_eq!(bindings[0].station_id, "station-a");
        assert_eq!(bindings[0].generation, 7);
        assert_eq!(manager.validate_bindings(&bindings), Ok(()));
        assert_eq!(
            manager.resolve_bindings(&["missing".into()]),
            Err(StationHistoryError::HistoryNotFound)
        );
    }

    #[test]
    fn revision_cas_and_disable_prevent_stale_trendlog_binding() {
        let mut manager = manager();
        assert_eq!(
            manager.update_enabled("history-a", 9, false),
            Err(StationHistoryError::RevisionConflict)
        );
        assert_eq!(manager.update_enabled("history-a", 1, false), Ok(2));
        assert_eq!(
            manager.resolve_bindings(&["history-a".into()]),
            Err(StationHistoryError::HistoryDisabled)
        );
    }

    #[test]
    fn attached_trendlog_prevents_history_deletion_until_detached() {
        let mut manager = manager();
        manager
            .attach_trend_log(123, 9, &["history-a".into()])
            .unwrap();
        assert_eq!(
            manager.remove("history-a", 1),
            Err(StationHistoryError::HistoryInUse)
        );
        manager.detach_trend_log(123, 9).unwrap();
        assert!(manager.remove("history-a", 1).is_ok());
    }

    #[test]
    fn synchronizes_trendlog_dependencies_and_rejects_missing_history() {
        let mut manager = manager();
        assert_eq!(
            manager.synchronize_trend_logs(&[(123, 9, vec!["history-a".into()])]),
            Ok(())
        );
        assert_eq!(
            manager.remove("history-a", 1),
            Err(StationHistoryError::HistoryInUse)
        );
        assert_eq!(
            manager.synchronize_trend_logs(&[(123, 10, vec!["missing".into()])]),
            Err(StationHistoryError::HistoryNotFound)
        );
        // A failed replacement is atomic: the last valid dependency remains.
        assert_eq!(
            manager.remove("history-a", 1),
            Err(StationHistoryError::HistoryInUse)
        );
        manager.synchronize_trend_logs(&[]).unwrap();
        assert!(manager.remove("history-a", 1).is_ok());
    }

    #[test]
    fn trendlog_dependency_key_includes_device_instance() {
        let mut manager = manager();
        assert_eq!(
            manager.synchronize_trend_logs(&[
                (100, 9, vec!["history-a".into()]),
                (101, 9, vec!["history-a".into()]),
            ]),
            Ok(())
        );
    }

    #[test]
    fn trendlog_detach_uses_the_same_device_scoped_key_as_synchronization() {
        let mut manager = manager();
        manager
            .synchronize_trend_logs(&[
                (123, 9, vec!["history-a".into()]),
                (124, 9, vec!["history-a".into()]),
            ])
            .unwrap();

        manager.detach_trend_log(123, 9).unwrap();
        assert_eq!(
            manager.remove("history-a", 1),
            Err(StationHistoryError::HistoryInUse)
        );
        manager.detach_trend_log(124, 9).unwrap();
        assert!(manager.remove("history-a", 1).is_ok());
    }

    #[test]
    fn rejects_duplicate_ids_and_stale_generation() {
        let mut manager = manager();
        assert_eq!(
            manager.resolve_bindings(&["history-a".into(), "history-a".into()]),
            Err(StationHistoryError::DuplicateHistory)
        );
        assert_eq!(
            manager.register(StationHistoryDescriptor {
                history_id: "history-b".into(),
                point_id: "point-b".into(),
                generation: 6,
                revision: 1,
                enabled: true
            }),
            Err(StationHistoryError::GenerationMismatch)
        );
    }
}

//! Trusted Station command-source registry.
//!
//! Durable command ownership and leases live in CommandAuthorityStore WAL.
//! This module contains only the Station composition registry that determines
//! which command sources are enabled and what typed priority they may assert.
//! It intentionally does not keep a second copy of point owners.

use crate::command_authority::CommandPriority;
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
            Self::Operator | Self::RemoteStation | Self::InternalService => {
                CommandPriority::Operator
            }
            Self::Safety => CommandPriority::Safety,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationCommandSourceError {
    InvalidConfiguration,
    InvalidSource,
    DuplicateSource,
    SourceNotRegistered,
    IncompleteSourceRegistry,
    FencingMismatch,
}

#[derive(Clone, Debug)]
pub struct StationCommandSourceRegistry {
    generation: u64,
    fencing_epoch: u64,
    registered_sources: BTreeMap<StationCommandSource, BTreeSet<String>>,
}

impl StationCommandSourceRegistry {
    pub fn new(generation: u64, fencing_epoch: u64) -> Result<Self, StationCommandSourceError> {
        if generation == 0 || fencing_epoch == 0 {
            return Err(StationCommandSourceError::InvalidConfiguration);
        }
        Ok(Self {
            generation,
            fencing_epoch,
            registered_sources: BTreeMap::new(),
        })
    }

    /// Register a source only from trusted Station composition, never from an API request.
    pub fn register_source(
        &mut self,
        source: StationCommandSource,
        source_id: String,
    ) -> Result<(), StationCommandSourceError> {
        if source_id.trim().is_empty()
            || source_id.len() > 128
            || source_id.bytes().any(|b| b.is_ascii_control())
        {
            return Err(StationCommandSourceError::InvalidSource);
        }
        let ids = self.registered_sources.entry(source).or_default();
        if !ids.insert(source_id) {
            return Err(StationCommandSourceError::DuplicateSource);
        }
        Ok(())
    }

    pub fn ready(&self) -> bool {
        StationCommandSource::REQUIRED.iter().all(|source| {
            self.registered_sources
                .get(source)
                .is_some_and(|ids| !ids.is_empty())
        })
    }

    /// A physical write is admissible only when every Station command source
    /// has registered its trusted adapter. Authentication of the Operator
    /// alone is insufficient: an unregistered Safety/FBD/Schedule source could
    /// otherwise be bypassed by an Operator write.
    pub fn ready_for_operator_write(&self) -> bool {
        self.ready() && self.has_source(StationCommandSource::Operator)
    }

    pub fn has_source(&self, source: StationCommandSource) -> bool {
        self.registered_sources
            .get(&source)
            .is_some_and(|ids| !ids.is_empty())
    }

    pub fn matches_fence(&self, generation: u64, fencing_epoch: u64) -> bool {
        self.generation == generation && self.fencing_epoch == fencing_epoch
    }

    pub fn fencing_epoch(&self) -> u64 {
        self.fencing_epoch
    }

    /// Resolve a source identity to a trusted command priority. Operator
    /// identities are supplied by the authenticated IdentityStore; the
    /// wildcard registration enables that verified identity class only.
    pub fn priority_for(
        &self,
        source: StationCommandSource,
        source_id: &str,
    ) -> Result<CommandPriority, StationCommandSourceError> {
        let registered = self.registered_sources.get(&source).is_some_and(|ids| {
            ids.contains(source_id)
                || (source == StationCommandSource::Operator && ids.contains("*"))
        });
        if !registered {
            return Err(StationCommandSourceError::SourceNotRegistered);
        }
        Ok(source.priority())
    }

    pub fn validate_priority_identity(
        &self,
        priority: CommandPriority,
        source_id: &str,
    ) -> Result<(), StationCommandSourceError> {
        if !self.ready() {
            return Err(StationCommandSourceError::IncompleteSourceRegistry);
        }
        let source = match priority {
            CommandPriority::Schedule => StationCommandSource::Schedule,
            CommandPriority::Fbd => StationCommandSource::Fbd,
            CommandPriority::Operator => {
                // Only authenticated operators may use the generic Operator
                // class; internal non-operator services must register explicitly
                // and receive their own priority policy in a later extension.
                StationCommandSource::Operator
            }
            CommandPriority::Safety => StationCommandSource::Safety,
        };
        self.priority_for(source, source_id).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> StationCommandSourceRegistry {
        let mut registry = StationCommandSourceRegistry::new(7, 3).unwrap();
        registry
            .register_source(StationCommandSource::Schedule, "schedule-engine".into())
            .unwrap();
        registry
            .register_source(StationCommandSource::Fbd, "fbd-scheduler".into())
            .unwrap();
        registry
            .register_source(StationCommandSource::Operator, "*".into())
            .unwrap();
        registry
            .register_source(StationCommandSource::Safety, "safety-engine".into())
            .unwrap();
        registry
            .register_source(StationCommandSource::RemoteStation, "remote-station".into())
            .unwrap();
        registry
            .register_source(
                StationCommandSource::InternalService,
                "internal-service".into(),
            )
            .unwrap();
        registry
    }

    #[test]
    fn registry_is_not_ready_until_all_station_sources_are_registered() {
        let mut registry = StationCommandSourceRegistry::new(7, 3).unwrap();
        assert!(!registry.ready());
        assert_eq!(
            registry.priority_for(StationCommandSource::Operator, "operator-1"),
            Err(StationCommandSourceError::SourceNotRegistered)
        );
        for source in StationCommandSource::REQUIRED {
            let id = if source == StationCommandSource::Operator {
                "*"
            } else {
                "trusted-source"
            };
            registry.register_source(source, id.into()).unwrap();
        }
        assert!(registry.ready());
    }

    #[test]
    fn operator_write_is_blocked_until_every_station_source_is_registered() {
        let mut registry = StationCommandSourceRegistry::new(7, 3).unwrap();
        registry
            .register_source(StationCommandSource::Operator, "*".into())
            .unwrap();

        assert!(!registry.ready_for_operator_write());
        assert!(!registry.ready());
        assert_eq!(
            registry.priority_for(StationCommandSource::Operator, "authenticated-user-7"),
            Ok(CommandPriority::Operator)
        );
        for source in StationCommandSource::REQUIRED {
            if !registry.has_source(source) {
                let id = if source == StationCommandSource::Operator {
                    "*"
                } else {
                    "trusted-source"
                };
                registry.register_source(source, id.into()).unwrap();
            }
        }
        assert!(registry.ready_for_operator_write());
    }

    #[test]
    fn operator_relinquish_source_does_not_enable_new_writes() {
        let mut registry = StationCommandSourceRegistry::new(7, 3).unwrap();
        registry
            .register_source(StationCommandSource::Operator, "*".into())
            .unwrap();
        assert!(registry.has_source(StationCommandSource::Operator));
        assert!(!registry.ready());
        assert_eq!(
            registry.priority_for(StationCommandSource::Operator, "operator-42"),
            Ok(CommandPriority::Operator)
        );
    }

    #[test]
    fn typed_priorities_are_resolved_only_for_registered_source_classes() {
        let registry = registry();
        assert_eq!(
            registry.priority_for(StationCommandSource::Fbd, "fbd-scheduler"),
            Ok(CommandPriority::Fbd)
        );
        assert_eq!(
            registry.priority_for(StationCommandSource::Safety, "safety-engine"),
            Ok(CommandPriority::Safety)
        );
        assert_eq!(
            registry.priority_for(StationCommandSource::Operator, "operator-42"),
            Ok(CommandPriority::Operator)
        );
        assert_eq!(
            registry.priority_for(StationCommandSource::Fbd, "browser-client"),
            Err(StationCommandSourceError::SourceNotRegistered)
        );
        assert!(registry.matches_fence(7, 3));
        assert!(!registry.matches_fence(7, 4));
    }
}

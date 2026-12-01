//! Station Runtime foundation: canonical Point/Signal values, Generation fencing and WAL ownership.
//!
//! WAL codec/storage modules are nested here to make Station Runtime ownership explicit;
//! Rust Supervisor must not call them or own telemetry persistence.

#[path = "ingress_journal.rs"]
pub mod ingress_journal;
#[path = "ingress_journal_store.rs"]
pub mod ingress_journal_store;
//!
//! This module is deliberately independent from Host Control and Worker process
//! supervision. It does not execute FBD, arbitrate physical commands, or provide
//! a Worker IPC transport. Those responsibilities are introduced by later,
//! separately versioned Station Runtime stages.

use serde_json::Value;
use std::collections::BTreeMap;

/// Version of the canonical Point/Signal value envelope.
pub const POINT_VALUE_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointQuality {
    Good,
    Uncertain,
    Bad,
    CommLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StationRuntimeState {
    Prepared,
    Running,
    Stopped,
    Faulted,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointValue {
    pub value: Value,
    pub quality: PointQuality,
    /// Source wall-clock timestamp in Unix nanoseconds, only when supplied by source.
    pub source_timestamp_ns: Option<u64>,
    /// AVIC receive wall-clock timestamp in Unix nanoseconds.
    pub receive_timestamp_ns: u64,
    /// AVIC server/commit wall-clock timestamp in Unix nanoseconds.
    pub server_timestamp_ns: u64,
    pub source_id: String,
    /// Fencing generation of the active Worker/Runtime owner.
    pub generation: u64,
    /// Monotonic per-point sequence within a generation.
    pub sequence: u64,
    pub status_flags: u32,
    pub schema_version: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointPublishError {
    RuntimeNotRunning,
    InvalidPointId,
    InvalidSourceId,
    UnsupportedSchemaVersion,
    StaleGeneration { expected: u64, received: u64 },
    StaleSequence { current: u64, received: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeTransitionError {
    InvalidStationId,
    InvalidGeneration,
    InvalidState {
        current: StationRuntimeState,
        operation: &'static str,
    },
    GenerationMustIncrease {
        current: u64,
        requested: u64,
    },
}

/// Single-writer Point/Signal state owned by one Station Runtime instance.
/// Mutation requires &mut self; readers obtain consistent cloned snapshots.
#[derive(Debug)]
pub struct StationRuntime {
    station_id: String,
    generation: u64,
    state: StationRuntimeState,
    points: BTreeMap<String, PointValue>,
}

impl StationRuntime {
    pub fn new(
        station_id: impl Into<String>,
        generation: u64,
    ) -> Result<Self, RuntimeTransitionError> {
        let station_id = station_id.into();
        if station_id.trim().is_empty() {
            return Err(RuntimeTransitionError::InvalidStationId);
        }
        if generation == 0 {
            return Err(RuntimeTransitionError::InvalidGeneration);
        }
        Ok(Self {
            station_id,
            generation,
            state: StationRuntimeState::Prepared,
            points: BTreeMap::new(),
        })
    }

    pub fn station_id(&self) -> &str {
        &self.station_id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn state(&self) -> StationRuntimeState {
        self.state
    }

    pub fn start(&mut self) -> Result<(), RuntimeTransitionError> {
        if self.state != StationRuntimeState::Prepared {
            return Err(RuntimeTransitionError::InvalidState {
                current: self.state,
                operation: "start",
            });
        }
        self.state = StationRuntimeState::Running;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), RuntimeTransitionError> {
        if self.state != StationRuntimeState::Running {
            return Err(RuntimeTransitionError::InvalidState {
                current: self.state,
                operation: "stop",
            });
        }
        self.state = StationRuntimeState::Stopped;
        Ok(())
    }

    /// Mark a running runtime as faulted and reject further point publication.
    /// This local state transition is not HA fencing or process supervision.
    pub fn fault(&mut self) -> Result<(), RuntimeTransitionError> {
        if self.state != StationRuntimeState::Running {
            return Err(RuntimeTransitionError::InvalidState {
                current: self.state,
                operation: "fault",
            });
        }
        self.state = StationRuntimeState::Faulted;
        Ok(())
    }

    /// Prepare a newer generation after a clean stop or explicit fault.
    /// Old values are discarded; this is not Hot Reload or HA takeover.
    pub fn prepare_generation(&mut self, generation: u64) -> Result<(), RuntimeTransitionError> {
        if !matches!(
            self.state,
            StationRuntimeState::Stopped | StationRuntimeState::Faulted
        ) {
            return Err(RuntimeTransitionError::InvalidState {
                current: self.state,
                operation: "prepare_generation",
            });
        }
        if generation <= self.generation {
            return Err(RuntimeTransitionError::GenerationMustIncrease {
                current: self.generation,
                requested: generation,
            });
        }
        self.generation = generation;
        self.points.clear();
        self.state = StationRuntimeState::Prepared;
        Ok(())
    }

    /// Accept a value only from the active generation and only if its sequence
    /// advances the current value for that point. No timestamp is synthesized.
    pub fn publish_point(
        &mut self,
        point_id: impl Into<String>,
        point: PointValue,
    ) -> Result<(), PointPublishError> {
        if self.state != StationRuntimeState::Running {
            return Err(PointPublishError::RuntimeNotRunning);
        }
        let point_id = point_id.into();
        if point_id.trim().is_empty() {
            return Err(PointPublishError::InvalidPointId);
        }
        if point.source_id.trim().is_empty() {
            return Err(PointPublishError::InvalidSourceId);
        }
        if point.schema_version != POINT_VALUE_SCHEMA_VERSION {
            return Err(PointPublishError::UnsupportedSchemaVersion);
        }
        if point.generation != self.generation {
            return Err(PointPublishError::StaleGeneration {
                expected: self.generation,
                received: point.generation,
            });
        }
        if let Some(current) = self.points.get(&point_id) {
            if point.sequence <= current.sequence {
                return Err(PointPublishError::StaleSequence {
                    current: current.sequence,
                    received: point.sequence,
                });
            }
        }
        self.points.insert(point_id, point);
        Ok(())
    }

    pub fn point_snapshot(&self, point_id: &str) -> Option<PointValue> {
        self.points.get(point_id).cloned()
    }

    pub fn snapshot(&self) -> BTreeMap<String, PointValue> {
        self.points.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(generation: u64, sequence: u64) -> PointValue {
        PointValue {
            value: Value::from(21.5),
            quality: PointQuality::Good,
            source_timestamp_ns: None,
            receive_timestamp_ns: 10,
            server_timestamp_ns: 11,
            source_id: "worker:hvac-01".to_owned(),
            generation,
            sequence,
            status_flags: 0,
            schema_version: POINT_VALUE_SCHEMA_VERSION,
        }
    }

    #[test]
    fn point_values_are_accepted_only_while_runtime_is_running() {
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        assert_eq!(
            runtime.publish_point("space.temp", point(1, 1)),
            Err(PointPublishError::RuntimeNotRunning)
        );
        runtime.start().unwrap();
        assert_eq!(runtime.publish_point("space.temp", point(1, 1)), Ok(()));
    }

    #[test]
    fn stale_generation_and_sequence_are_rejected() {
        let mut runtime = StationRuntime::new("station-a", 4).unwrap();
        runtime.start().unwrap();
        assert_eq!(
            runtime.publish_point("space.temp", point(3, 99)),
            Err(PointPublishError::StaleGeneration {
                expected: 4,
                received: 3
            })
        );
        runtime.publish_point("space.temp", point(4, 7)).unwrap();
        assert_eq!(
            runtime.publish_point("space.temp", point(4, 6)),
            Err(PointPublishError::StaleSequence {
                current: 7,
                received: 6
            })
        );
    }

    #[test]
    fn generation_change_requires_stop_and_clears_old_snapshot() {
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        runtime.start().unwrap();
        runtime.publish_point("space.temp", point(1, 1)).unwrap();
        assert!(matches!(
            runtime.prepare_generation(2),
            Err(RuntimeTransitionError::InvalidState { .. })
        ));
        runtime.stop().unwrap();
        runtime.prepare_generation(2).unwrap();
        assert_eq!(runtime.generation(), 2);
        assert!(runtime.snapshot().is_empty());
        assert_eq!(runtime.state(), StationRuntimeState::Prepared);
    }

    #[test]
    fn faulted_runtime_rejects_publication_and_requires_new_generation_for_recovery() {
        let mut runtime = StationRuntime::new("station-a", 5).unwrap();
        runtime.start().unwrap();
        runtime.publish_point("space.temp", point(5, 1)).unwrap();

        runtime.fault().unwrap();
        assert_eq!(runtime.state(), StationRuntimeState::Faulted);
        assert_eq!(
            runtime.publish_point("space.temp", point(5, 2)),
            Err(PointPublishError::RuntimeNotRunning)
        );
        assert!(matches!(
            runtime.prepare_generation(5),
            Err(RuntimeTransitionError::GenerationMustIncrease {
                current: 5,
                requested: 5
            })
        ));

        runtime.prepare_generation(6).unwrap();
        assert_eq!(runtime.state(), StationRuntimeState::Prepared);
        assert_eq!(runtime.generation(), 6);
        assert!(runtime.snapshot().is_empty());
    }

    #[test]
    fn fault_transition_is_rejected_outside_running_state() {
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        assert!(matches!(
            runtime.fault(),
            Err(RuntimeTransitionError::InvalidState {
                current: StationRuntimeState::Prepared,
                operation: "fault"
            })
        ));
    }

    #[test]
    fn source_timestamp_is_not_fabricated() {
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        runtime.start().unwrap();
        runtime.publish_point("space.temp", point(1, 1)).unwrap();
        assert_eq!(
            runtime
                .point_snapshot("space.temp")
                .unwrap()
                .source_timestamp_ns,
            None
        );
    }
}

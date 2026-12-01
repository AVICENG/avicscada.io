//! Bounded Point Sequence tracking, distinct from Worker frame and native
//! protocol sequence numbers. The tracker is owned by one Station Runtime
//! Generation and stores at most one cursor per Manifest-bound point.

use crate::point_class_registry::{PointClassRegistry, PointClassRegistryError};
use crate::point_freshness::SequenceSemantics;
use crate::point_value_v2::WorkerSampleV2;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointSequenceError {
    Registry(PointClassRegistryError),
    TrackerGenerationMismatch {
        tracker_generation: u64,
        registry_generation: u64,
    },
    NonIncreasingSequence {
        point_id: String,
        previous: u64,
        received: u64,
    },
    CapacityExceeded {
        capacity: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointSequenceObservation {
    pub point_id: String,
    pub generation: u64,
    pub previous_sequence: Option<u64>,
    pub accepted_sequence: u64,
    /// Numeric gap count. For MonotonicOnly this is diagnostic only and does
    /// not prove loss because the source may suppress unchanged values.
    pub gap_count: u64,
    /// True only when the Manifest Point Class guarantees every emission.
    pub confirmed_loss: bool,
    pub semantics: SequenceSemantics,
}

/// Per-Generation point sequence cursors. Capacity is fixed from the active
/// Manifest binding count, so untrusted telemetry cannot grow this map without
/// bound. Construct a new tracker with the next Registry during atomic
/// Generation activation; never carry cursors across Generation boundaries.
#[derive(Clone, Debug)]
pub struct PointSequenceTracker {
    generation: u64,
    max_points: usize,
    last_sequence_by_point: BTreeMap<String, u64>,
}

impl PointSequenceTracker {
    pub fn new(registry: &PointClassRegistry) -> Self {
        Self {
            generation: registry.generation(),
            max_points: registry.binding_count(),
            last_sequence_by_point: BTreeMap::new(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn tracked_point_count(&self) -> usize {
        self.last_sequence_by_point.len()
    }

    pub fn observe_sample(
        &mut self,
        registry: &PointClassRegistry,
        sample: &WorkerSampleV2,
    ) -> Result<PointSequenceObservation, PointSequenceError> {
        if self.generation != registry.generation() {
            return Err(PointSequenceError::TrackerGenerationMismatch {
                tracker_generation: self.generation,
                registry_generation: registry.generation(),
            });
        }

        let class = registry
            .resolve_sample(sample)
            .map_err(PointSequenceError::Registry)?;
        let previous = self.last_sequence_by_point.get(&sample.point_id).copied();
        let gap_count = match previous {
            Some(last) if sample.point_sequence <= last => {
                return Err(PointSequenceError::NonIncreasingSequence {
                    point_id: sample.point_id.clone(),
                    previous: last,
                    received: sample.point_sequence,
                });
            }
            Some(last) => sample.point_sequence - last - 1,
            None => 0,
        };

        if previous.is_none()
            && self.last_sequence_by_point.len() >= self.max_points
        {
            return Err(PointSequenceError::CapacityExceeded {
                capacity: self.max_points,
            });
        }

        let semantics = class.sequence_semantics;
        self.last_sequence_by_point
            .insert(sample.point_id.clone(), sample.point_sequence);

        Ok(PointSequenceObservation {
            point_id: sample.point_id.clone(),
            generation: sample.generation,
            previous_sequence: previous,
            accepted_sequence: sample.point_sequence,
            gap_count,
            confirmed_loss: semantics == SequenceSemantics::ContiguousExpected && gap_count > 0,
            semantics,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point_class_registry::{
        ManifestPointClassBinding, StationManifestPointClassCatalog,
    };
    use crate::point_freshness::{PointClassDescriptor, PointSamplingPolicy};
    use crate::point_value_v2::{
        SourceQuality, SourceTimestampBasis, SourceTimestampQuality,
        POINT_VALUE_V2_SCHEMA_VERSION,
    };
    use serde_json::Value;

    fn registry(semantics: SequenceSemantics) -> PointClassRegistry {
        PointClassRegistry::load_after_manifest_verification(
            StationManifestPointClassCatalog {
                generation: 7,
                classes: vec![PointClassDescriptor {
                    class_id: "avic:periodic-analog".to_owned(),
                    class_version: "1.0.0".to_owned(),
                    sequence_semantics: semantics,
                    sampling: PointSamplingPolicy::Periodic {
                        expected_interval_ns: 1_000,
                        allowed_jitter_ns: 100,
                        missed_intervals: 2,
                        max_retry_budget_ns: 100,
                        at_risk_window_ns: 300,
                        emits_every_interval: semantics == SequenceSemantics::ContiguousExpected,
                    },
                }],
                bindings: vec![ManifestPointClassBinding {
                    point_id: "ahu.supply.temp".to_owned(),
                    source_id: "worker:bacnet-01".to_owned(),
                    class_id: "avic:periodic-analog".to_owned(),
                    class_version: "1.0.0".to_owned(),
                }],
            },
        )
        .unwrap()
    }

    fn sample(sequence: u64) -> WorkerSampleV2 {
        WorkerSampleV2 {
            point_id: "ahu.supply.temp".to_owned(),
            value: Value::from(21.5),
            source_quality: SourceQuality::Good,
            source_status: None,
            source_timestamp_ns: None,
            source_timestamp_basis: SourceTimestampBasis::NotProvided,
            source_timestamp_precision_ns: None,
            source_timestamp_quality: SourceTimestampQuality::Missing,
            native_source_sequence: Some(9001),
            source_id: "worker:bacnet-01".to_owned(),
            generation: 7,
            point_sequence: sequence,
            schema_version: POINT_VALUE_V2_SCHEMA_VERSION,
        }
    }

    #[test]
    fn first_sample_establishes_cursor_without_inferred_loss() {
        let registry = registry(SequenceSemantics::ContiguousExpected);
        let mut tracker = PointSequenceTracker::new(&registry);
        let observed = tracker.observe_sample(&registry, &sample(42)).unwrap();
        assert_eq!(observed.previous_sequence, None);
        assert_eq!(observed.gap_count, 0);
        assert!(!observed.confirmed_loss);
        assert_eq!(tracker.tracked_point_count(), 1);
    }

    #[test]
    fn monotonic_only_gap_is_diagnostic_not_confirmed_loss() {
        let registry = registry(SequenceSemantics::MonotonicOnly);
        let mut tracker = PointSequenceTracker::new(&registry);
        tracker.observe_sample(&registry, &sample(10)).unwrap();
        let observed = tracker.observe_sample(&registry, &sample(14)).unwrap();
        assert_eq!(observed.gap_count, 3);
        assert!(!observed.confirmed_loss);
    }

    #[test]
    fn contiguous_expected_gap_is_confirmed_loss() {
        let registry = registry(SequenceSemantics::ContiguousExpected);
        let mut tracker = PointSequenceTracker::new(&registry);
        tracker.observe_sample(&registry, &sample(10)).unwrap();
        let observed = tracker.observe_sample(&registry, &sample(14)).unwrap();
        assert_eq!(observed.gap_count, 3);
        assert!(observed.confirmed_loss);
        assert_eq!(observed.previous_sequence, Some(10));
    }

    #[test]
    fn accepted_gap_advances_cursor_for_next_sample() {
        let registry = registry(SequenceSemantics::ContiguousExpected);
        let mut tracker = PointSequenceTracker::new(&registry);
        tracker.observe_sample(&registry, &sample(10)).unwrap();
        tracker.observe_sample(&registry, &sample(14)).unwrap();
        let observed = tracker.observe_sample(&registry, &sample(15)).unwrap();
        assert_eq!(observed.previous_sequence, Some(14));
        assert_eq!(observed.gap_count, 0);
        assert!(!observed.confirmed_loss);
    }

    #[test]
    fn duplicate_sequence_is_rejected_without_cursor_mutation() {
        let registry = registry(SequenceSemantics::MonotonicOnly);
        let mut tracker = PointSequenceTracker::new(&registry);
        tracker.observe_sample(&registry, &sample(10)).unwrap();
        assert!(matches!(
            tracker.observe_sample(&registry, &sample(10)),
            Err(PointSequenceError::NonIncreasingSequence { .. })
        ));
        assert_eq!(tracker.tracked_point_count(), 1);
        let next = tracker.observe_sample(&registry, &sample(11)).unwrap();
        assert_eq!(next.previous_sequence, Some(10));
    }

    #[test]
    fn out_of_order_sequence_is_rejected_without_cursor_mutation() {
        let registry = registry(SequenceSemantics::MonotonicOnly);
        let mut tracker = PointSequenceTracker::new(&registry);
        tracker.observe_sample(&registry, &sample(10)).unwrap();
        assert!(matches!(
            tracker.observe_sample(&registry, &sample(9)),
            Err(PointSequenceError::NonIncreasingSequence { .. })
        ));
        let next = tracker.observe_sample(&registry, &sample(12)).unwrap();
        assert_eq!(next.previous_sequence, Some(10));
        assert_eq!(next.gap_count, 1);
    }

    #[test]
    fn stale_generation_is_rejected_by_registry() {
        let registry = registry(SequenceSemantics::MonotonicOnly);
        let mut tracker = PointSequenceTracker::new(&registry);
        let mut old = sample(10);
        old.generation = 6;
        assert!(matches!(
            tracker.observe_sample(&registry, &old),
            Err(PointSequenceError::Registry(
                PointClassRegistryError::GenerationMismatch { .. }
            ))
        ));
        assert_eq!(tracker.tracked_point_count(), 0);
    }

    #[test]
    fn tracker_and_registry_generation_must_match() {
        let first = registry(SequenceSemantics::MonotonicOnly);
        let second = PointClassRegistry::load_after_manifest_verification(
            StationManifestPointClassCatalog {
                generation: 8,
                classes: vec![PointClassDescriptor {
                    class_id: "avic:periodic-analog".to_owned(),
                    class_version: "1.0.0".to_owned(),
                    sequence_semantics: SequenceSemantics::MonotonicOnly,
                    sampling: PointSamplingPolicy::Periodic {
                        expected_interval_ns: 1_000,
                        allowed_jitter_ns: 100,
                        missed_intervals: 2,
                        max_retry_budget_ns: 100,
                        at_risk_window_ns: 300,
                        emits_every_interval: false,
                    },
                }],
                bindings: vec![ManifestPointClassBinding {
                    point_id: "ahu.supply.temp".to_owned(),
                    source_id: "worker:bacnet-01".to_owned(),
                    class_id: "avic:periodic-analog".to_owned(),
                    class_version: "1.0.0".to_owned(),
                }],
            },
        )
        .unwrap();
        let mut tracker = PointSequenceTracker::new(&first);
        assert!(matches!(
            tracker.observe_sample(&second, &sample(10)),
            Err(PointSequenceError::TrackerGenerationMismatch {
                tracker_generation: 7,
                registry_generation: 8
            })
        ));
    }
}

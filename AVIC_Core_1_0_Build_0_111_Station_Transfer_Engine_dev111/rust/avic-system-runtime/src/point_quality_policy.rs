//! Pure Point Quality decision policy for Station Runtime.
//!
//! This module combines a Manifest-resolved Point Class, a validated Worker
//! sample and monotonic freshness evidence. It does not mutate canonical point
//! state, schedule timers, persist transitions, or synthesize missing samples.

use crate::point_class_registry::{PointClassRegistry, PointClassRegistryError};
use crate::point_freshness::{
    evaluate_point_freshness, FreshnessEvaluation, FreshnessObservation, PointFreshnessError,
};
use crate::point_sequence_tracker::{PointSequenceError, PointSequenceTracker};
use crate::point_value_v2::{
    EffectiveQuality, FreshnessBasis, FreshnessState, QualityReason, SourceQuality,
    SourceTimestampQuality, WorkerSampleV2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QualityDecision {
    pub effective_quality: EffectiveQuality,
    pub reason: QualityReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointQualityPolicyError {
    FreshnessBasisMismatch {
        state: FreshnessState,
        basis: FreshnessBasis,
    },
    Registry(PointClassRegistryError),
    Freshness(PointFreshnessError),
    Sequence(PointSequenceError),
}

/// Map source and freshness evidence using an explicit conservative precedence:
/// expired communication evidence > source-reported Bad > source uncertainty
/// > invalid/untrusted source timestamp > confirmed point-sequence loss
/// > freshness at-risk > Good.
///
/// SourceQuality::Unknown is never promoted to Good. Missing source timestamps
/// are accepted as Missing metadata; they are not silently treated as valid.
pub fn decide_effective_quality(
    source_quality: SourceQuality,
    timestamp_quality: SourceTimestampQuality,
    freshness: FreshnessEvaluation,
) -> Result<QualityDecision, PointQualityPolicyError> {
    decide_effective_quality_with_sequence(source_quality, timestamp_quality, freshness, false)
}

/// Apply the same decision table while incorporating only a Point Class
/// ContiguousExpected gap confirmed by the Generation-scoped Point tracker.
pub fn decide_effective_quality_with_sequence(
    source_quality: SourceQuality,
    timestamp_quality: SourceTimestampQuality,
    freshness: FreshnessEvaluation,
    confirmed_sequence_loss: bool,
) -> Result<QualityDecision, PointQualityPolicyError> {
    let basis_matches = match freshness.state {
        FreshnessState::NotApplicable => freshness.basis == FreshnessBasis::None,
        FreshnessState::Fresh | FreshnessState::AtRisk | FreshnessState::Expired => {
            freshness.basis != FreshnessBasis::None
        }
    };
    if !basis_matches {
        return Err(PointQualityPolicyError::FreshnessBasisMismatch {
            state: freshness.state,
            basis: freshness.basis,
        });
    }

    if freshness.state == FreshnessState::Expired {
        let reason = if freshness.basis == FreshnessBasis::SubscriptionLease {
            QualityReason::SubscriptionLeaseExpired
        } else {
            QualityReason::FreshnessExpired
        };
        return Ok(QualityDecision {
            effective_quality: EffectiveQuality::CommLost,
            reason,
        });
    }

    if source_quality == SourceQuality::Bad {
        return Ok(QualityDecision {
            effective_quality: EffectiveQuality::Bad,
            reason: QualityReason::SourceBad,
        });
    }
    if source_quality == SourceQuality::Uncertain {
        return Ok(QualityDecision {
            effective_quality: EffectiveQuality::Uncertain,
            reason: QualityReason::SourceUncertain,
        });
    }
    if source_quality == SourceQuality::Unknown {
        return Ok(QualityDecision {
            effective_quality: EffectiveQuality::Uncertain,
            reason: QualityReason::SourceStatusUnknown,
        });
    }
    if matches!(
        timestamp_quality,
        SourceTimestampQuality::Invalid | SourceTimestampQuality::Untrusted
    ) {
        return Ok(QualityDecision {
            effective_quality: EffectiveQuality::Uncertain,
            reason: QualityReason::SourceTimestampInvalid,
        });
    }
    if confirmed_sequence_loss {
        return Ok(QualityDecision {
            effective_quality: EffectiveQuality::Uncertain,
            reason: QualityReason::PointSequenceGap,
        });
    }
    if freshness.state == FreshnessState::AtRisk {
        return Ok(QualityDecision {
            effective_quality: EffectiveQuality::Uncertain,
            reason: QualityReason::FreshnessAtRisk,
        });
    }

    Ok(QualityDecision {
        effective_quality: EffectiveQuality::Good,
        reason: QualityReason::None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleQualityEvaluation {
    pub point_id: String,
    pub source_id: String,
    pub generation: u64,
    pub point_sequence: u64,
    pub point_class_id: String,
    pub point_class_version: String,
    pub freshness: FreshnessEvaluation,
    pub decision: QualityDecision,
}

fn sample_evaluation(
    sample: &WorkerSampleV2,
    class_id: &str,
    class_version: &str,
    freshness: FreshnessEvaluation,
    decision: QualityDecision,
) -> SampleQualityEvaluation {
    SampleQualityEvaluation {
        point_id: sample.point_id.clone(),
        source_id: sample.source_id.clone(),
        generation: sample.generation,
        point_sequence: sample.point_sequence,
        point_class_id: class_id.to_owned(),
        point_class_version: class_version.to_owned(),
        freshness,
        decision,
    }
}

/// Resolve the Point Class exclusively from the active Manifest registry,
/// evaluate its monotonic freshness policy, then map source quality. This is
/// a pure decision primitive; Station Runtime still owns atomic state updates.
pub fn evaluate_sample_quality(
    registry: &PointClassRegistry,
    sample: &WorkerSampleV2,
    observation: FreshnessObservation,
    now_monotonic_ns: u64,
) -> Result<SampleQualityEvaluation, PointQualityPolicyError> {
    let class = registry
        .resolve_sample(sample)
        .map_err(PointQualityPolicyError::Registry)?;
    let freshness = evaluate_point_freshness(class, observation, now_monotonic_ns)
        .map_err(PointQualityPolicyError::Freshness)?;
    let decision = decide_effective_quality(
        sample.source_quality,
        sample.source_timestamp_quality,
        freshness,
    )?;

    Ok(sample_evaluation(
        sample,
        &class.class_id,
        &class.class_version,
        freshness,
        decision,
    ))
}

/// Evaluate one sample with the Generation-scoped Point Sequence tracker.
/// Freshness is evaluated before the tracker mutates its cursor. A confirmed
/// ContiguousExpected gap degrades this decision to UNCERTAIN, never COMM_LOST.
pub fn evaluate_sample_quality_with_sequence(
    registry: &PointClassRegistry,
    sequence_tracker: &mut PointSequenceTracker,
    sample: &WorkerSampleV2,
    observation: FreshnessObservation,
    now_monotonic_ns: u64,
) -> Result<SampleQualityEvaluation, PointQualityPolicyError> {
    let class = registry
        .resolve_sample(sample)
        .map_err(PointQualityPolicyError::Registry)?;
    let freshness = evaluate_point_freshness(class, observation, now_monotonic_ns)
        .map_err(PointQualityPolicyError::Freshness)?;
    let sequence = sequence_tracker
        .observe_sample(registry, sample)
        .map_err(PointQualityPolicyError::Sequence)?;
    let decision = decide_effective_quality_with_sequence(
        sample.source_quality,
        sample.source_timestamp_quality,
        freshness,
        sequence.confirmed_loss,
    )?;

    Ok(sample_evaluation(
        sample,
        &class.class_id,
        &class.class_version,
        freshness,
        decision,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point_class_registry::{
        ManifestPointClassBinding, PointClassRegistry, StationManifestPointClassCatalog,
    };
    use crate::point_freshness::{PointClassDescriptor, PointSamplingPolicy, SequenceSemantics};
    use crate::point_value_v2::{SourceTimestampBasis, POINT_VALUE_V2_SCHEMA_VERSION};
    use serde_json::Value;

    fn evaluation(state: FreshnessState, basis: FreshnessBasis) -> FreshnessEvaluation {
        FreshnessEvaluation {
            state,
            basis,
            age_ns: None,
            remaining_ns: None,
            deadline_monotonic_ns: None,
        }
    }

    fn registry_with_semantics(semantics: SequenceSemantics) -> PointClassRegistry {
        PointClassRegistry::load_after_manifest_verification(StationManifestPointClassCatalog {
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
        })
        .unwrap()
    }

    fn registry() -> PointClassRegistry {
        registry_with_semantics(SequenceSemantics::MonotonicOnly)
    }

    fn sample_with_sequence(sequence: u64) -> WorkerSampleV2 {
        WorkerSampleV2 {
            point_id: "ahu.supply.temp".to_owned(),
            value: Value::from(21.5),
            source_quality: SourceQuality::Good,
            source_status: None,
            source_timestamp_ns: None,
            source_timestamp_basis: SourceTimestampBasis::NotProvided,
            source_timestamp_precision_ns: None,
            source_timestamp_quality: SourceTimestampQuality::Missing,
            native_source_sequence: Some(12),
            source_id: "worker:bacnet-01".to_owned(),
            generation: 7,
            point_sequence: sequence,
            schema_version: POINT_VALUE_V2_SCHEMA_VERSION,
        }
    }

    fn sample() -> WorkerSampleV2 {
        sample_with_sequence(4)
    }

    fn observation() -> FreshnessObservation {
        FreshnessObservation {
            last_sample_monotonic_ns: Some(1_000),
            last_reaffirmation_monotonic_ns: None,
            subscription_lease_expires_monotonic_ns: None,
        }
    }

    #[test]
    fn expired_subscription_lease_maps_to_comm_lost() {
        let result = decide_effective_quality(
            SourceQuality::Good,
            SourceTimestampQuality::Missing,
            evaluation(FreshnessState::Expired, FreshnessBasis::SubscriptionLease),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::CommLost);
        assert_eq!(result.reason, QualityReason::SubscriptionLeaseExpired);
    }

    #[test]
    fn expired_receive_freshness_maps_to_comm_lost() {
        let result = decide_effective_quality(
            SourceQuality::Good,
            SourceTimestampQuality::Valid,
            evaluation(FreshnessState::Expired, FreshnessBasis::ReceiveTime),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::CommLost);
        assert_eq!(result.reason, QualityReason::FreshnessExpired);
    }

    #[test]
    fn at_risk_maps_good_source_to_uncertain() {
        let result = decide_effective_quality(
            SourceQuality::Good,
            SourceTimestampQuality::Missing,
            evaluation(FreshnessState::AtRisk, FreshnessBasis::ReceiveTime),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::Uncertain);
        assert_eq!(result.reason, QualityReason::FreshnessAtRisk);
    }

    #[test]
    fn fresh_good_source_maps_to_good() {
        let result = decide_effective_quality(
            SourceQuality::Good,
            SourceTimestampQuality::Valid,
            evaluation(FreshnessState::Fresh, FreshnessBasis::ReceiveTime),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::Good);
        assert_eq!(result.reason, QualityReason::None);
    }

    #[test]
    fn not_applicable_good_source_with_missing_timestamp_remains_good() {
        let result = decide_effective_quality(
            SourceQuality::Good,
            SourceTimestampQuality::Missing,
            evaluation(FreshnessState::NotApplicable, FreshnessBasis::None),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::Good);
        assert_eq!(result.reason, QualityReason::None);
    }

    #[test]
    fn source_uncertain_is_preserved() {
        let result = decide_effective_quality(
            SourceQuality::Uncertain,
            SourceTimestampQuality::Valid,
            evaluation(FreshnessState::Fresh, FreshnessBasis::ReceiveTime),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::Uncertain);
        assert_eq!(result.reason, QualityReason::SourceUncertain);
    }

    #[test]
    fn source_bad_is_never_downgraded_to_uncertain() {
        let result = decide_effective_quality(
            SourceQuality::Bad,
            SourceTimestampQuality::Valid,
            evaluation(FreshnessState::Fresh, FreshnessBasis::ReceiveTime),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::Bad);
        assert_eq!(result.reason, QualityReason::SourceBad);
    }

    #[test]
    fn unknown_source_quality_fails_conservatively_to_uncertain() {
        let result = decide_effective_quality(
            SourceQuality::Unknown,
            SourceTimestampQuality::Missing,
            evaluation(FreshnessState::Fresh, FreshnessBasis::ReceiveTime),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::Uncertain);
        assert_eq!(result.reason, QualityReason::SourceStatusUnknown);
    }

    #[test]
    fn invalid_or_untrusted_source_timestamp_prevents_good() {
        for quality in [
            SourceTimestampQuality::Invalid,
            SourceTimestampQuality::Untrusted,
        ] {
            let result = decide_effective_quality(
                SourceQuality::Good,
                quality,
                evaluation(FreshnessState::Fresh, FreshnessBasis::ReceiveTime),
            )
            .unwrap();
            assert_eq!(result.effective_quality, EffectiveQuality::Uncertain);
            assert_eq!(result.reason, QualityReason::SourceTimestampInvalid);
        }
    }

    #[test]
    fn expired_freshness_takes_precedence_over_last_source_bad() {
        let result = decide_effective_quality(
            SourceQuality::Bad,
            SourceTimestampQuality::Valid,
            evaluation(FreshnessState::Expired, FreshnessBasis::ReceiveTime),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::CommLost);
        assert_eq!(result.reason, QualityReason::FreshnessExpired);
    }

    #[test]
    fn source_bad_takes_precedence_over_at_risk() {
        let result = decide_effective_quality(
            SourceQuality::Bad,
            SourceTimestampQuality::Valid,
            evaluation(FreshnessState::AtRisk, FreshnessBasis::ReceiveTime),
        )
        .unwrap();
        assert_eq!(result.effective_quality, EffectiveQuality::Bad);
        assert_eq!(result.reason, QualityReason::SourceBad);
    }

    #[test]
    fn rejects_freshness_state_basis_mismatch() {
        assert!(matches!(
            decide_effective_quality(
                SourceQuality::Good,
                SourceTimestampQuality::Missing,
                evaluation(FreshnessState::NotApplicable, FreshnessBasis::ReceiveTime),
            ),
            Err(PointQualityPolicyError::FreshnessBasisMismatch { .. })
        ));
    }

    #[test]
    fn registry_and_freshness_are_resolved_for_each_sample() {
        let result = evaluate_sample_quality(&registry(), &sample(), observation(), 1_500).unwrap();
        assert_eq!(result.point_id, "ahu.supply.temp");
        assert_eq!(result.point_class_id, "avic:periodic-analog");
        assert_eq!(result.point_class_version, "1.0.0");
        assert_eq!(result.freshness.state, FreshnessState::Fresh);
        assert_eq!(result.decision.effective_quality, EffectiveQuality::Good);
    }

    #[test]
    fn registry_generation_fences_sample_before_quality_mapping() {
        let mut old = sample();
        old.generation = 6;
        assert!(matches!(
            evaluate_sample_quality(&registry(), &old, FreshnessObservation::default(), 2_000,),
            Err(PointQualityPolicyError::Registry(
                PointClassRegistryError::GenerationMismatch { .. }
            ))
        ));
    }

    #[test]
    fn contiguous_expected_gap_degrades_quality_to_uncertain() {
        let registry = registry_with_semantics(SequenceSemantics::ContiguousExpected);
        let mut tracker = PointSequenceTracker::new(&registry);
        let first = evaluate_sample_quality_with_sequence(
            &registry,
            &mut tracker,
            &sample_with_sequence(10),
            observation(),
            1_500,
        )
        .unwrap();
        assert_eq!(first.decision.effective_quality, EffectiveQuality::Good);

        let second = evaluate_sample_quality_with_sequence(
            &registry,
            &mut tracker,
            &sample_with_sequence(14),
            observation(),
            1_500,
        )
        .unwrap();
        assert_eq!(
            second.decision.effective_quality,
            EffectiveQuality::Uncertain
        );
        assert_eq!(second.decision.reason, QualityReason::PointSequenceGap);
        assert_eq!(second.freshness.state, FreshnessState::Fresh);
    }

    #[test]
    fn monotonic_only_numeric_gap_does_not_degrade_quality() {
        let registry = registry();
        let mut tracker = PointSequenceTracker::new(&registry);
        evaluate_sample_quality_with_sequence(
            &registry,
            &mut tracker,
            &sample_with_sequence(10),
            observation(),
            1_500,
        )
        .unwrap();
        let second = evaluate_sample_quality_with_sequence(
            &registry,
            &mut tracker,
            &sample_with_sequence(14),
            observation(),
            1_500,
        )
        .unwrap();
        assert_eq!(second.decision.effective_quality, EffectiveQuality::Good);
        assert_eq!(second.decision.reason, QualityReason::None);
    }
}

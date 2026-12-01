//! Deterministic Point Class policy validation and monotonic freshness evaluation.
//!
//! This is an additive policy/evaluator foundation. It does not own PointValue,
//! schedule background timers, mutate EffectiveQuality, or infer source timestamps.
//! Rust Station Runtime remains the sole production owner and must call this
//! evaluator with its monotonic clock and Manifest-resolved Point Class.

use crate::point_value_v2::{FreshnessBasis, FreshnessState};
use std::cmp::max;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SequenceSemantics {
    MonotonicOnly,
    ContiguousExpected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartialWindowPolicy {
    RejectIncomplete,
    AcceptWithUncertain,
    EmitPartial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnChangeRefreshPolicy {
    None,
    PeriodicReaffirmation {
        interval_ns: u64,
        allowed_jitter_ns: u64,
        missed_intervals: u32,
        max_retry_budget_ns: u64,
        at_risk_window_ns: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointSamplingPolicy {
    Periodic {
        expected_interval_ns: u64,
        allowed_jitter_ns: u64,
        missed_intervals: u32,
        max_retry_budget_ns: u64,
        at_risk_window_ns: u64,
        emits_every_interval: bool,
    },
    OnChange {
        refresh: OnChangeRefreshPolicy,
    },
    EventDriven {
        subscription_lease_ns: Option<u64>,
        at_risk_window_ns: u64,
    },
    OnDemand {
        request_timeout_ns: u64,
        max_retry_budget_ns: u64,
    },
    Aggregated {
        aggregation_window_ns: u64,
        expected_publish_interval_ns: u64,
        allowed_jitter_ns: u64,
        missed_intervals: u32,
        max_retry_budget_ns: u64,
        at_risk_window_ns: u64,
        emits_every_window: bool,
        partial_window_policy: PartialWindowPolicy,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointClassDescriptor {
    pub class_id: String,
    pub class_version: String,
    pub sequence_semantics: SequenceSemantics,
    pub sampling: PointSamplingPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointClassValidationError {
    InvalidClassId,
    InvalidClassVersion,
    ZeroInterval,
    ZeroMissedIntervals,
    InvalidAtRiskWindow,
    DeadlineArithmeticOverflow,
    InvalidSequenceSemantics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointFreshnessError {
    InvalidPointClass(PointClassValidationError),
    MonotonicClockRegression,
    DeadlineArithmeticOverflow,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FreshnessObservation {
    /// Last accepted measurement sample, in Station Runtime monotonic nanoseconds.
    pub last_sample_monotonic_ns: Option<u64>,
    /// Last protocol/class-approved reaffirmation; it does not rewrite value or source timestamp.
    pub last_reaffirmation_monotonic_ns: Option<u64>,
    /// Absolute monotonic expiry tick for a healthy event subscription lease.
    pub subscription_lease_expires_monotonic_ns: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreshnessEvaluation {
    pub state: FreshnessState,
    pub basis: FreshnessBasis,
    pub age_ns: Option<u64>,
    pub remaining_ns: Option<u64>,
    pub deadline_monotonic_ns: Option<u64>,
}

impl FreshnessEvaluation {
    const fn not_applicable() -> Self {
        Self {
            state: FreshnessState::NotApplicable,
            basis: FreshnessBasis::None,
            age_ns: None,
            remaining_ns: None,
            deadline_monotonic_ns: None,
        }
    }
}

fn valid_identifier(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

fn checked_deadline_budget(
    interval_ns: u64,
    missed_intervals: u32,
    allowed_jitter_ns: u64,
    retry_budget_ns: u64,
) -> Result<u64, PointClassValidationError> {
    if interval_ns == 0 {
        return Err(PointClassValidationError::ZeroInterval);
    }
    if missed_intervals == 0 {
        return Err(PointClassValidationError::ZeroMissedIntervals);
    }
    interval_ns
        .checked_mul(u64::from(missed_intervals))
        .and_then(|value| value.checked_add(allowed_jitter_ns))
        .and_then(|value| value.checked_add(retry_budget_ns))
        .ok_or(PointClassValidationError::DeadlineArithmeticOverflow)
}

impl PointClassDescriptor {
    pub fn delivery_mode(&self) -> &'static str {
        match self.sampling {
            PointSamplingPolicy::Periodic { .. } => "PERIODIC",
            PointSamplingPolicy::OnChange { .. } => "ON_CHANGE",
            PointSamplingPolicy::EventDriven { .. } => "EVENT_DRIVEN",
            PointSamplingPolicy::OnDemand { .. } => "ON_DEMAND",
            PointSamplingPolicy::Aggregated { .. } => "AGGREGATED",
        }
    }

    pub fn validate(&self) -> Result<(), PointClassValidationError> {
        if !valid_identifier(&self.class_id, 128) {
            return Err(PointClassValidationError::InvalidClassId);
        }
        if !valid_identifier(&self.class_version, 64) {
            return Err(PointClassValidationError::InvalidClassVersion);
        }

        let contiguous_guaranteed = match self.sampling {
            PointSamplingPolicy::Periodic {
                expected_interval_ns,
                allowed_jitter_ns,
                missed_intervals,
                max_retry_budget_ns,
                at_risk_window_ns,
                emits_every_interval,
            } => {
                let budget = checked_deadline_budget(
                    expected_interval_ns,
                    missed_intervals,
                    allowed_jitter_ns,
                    max_retry_budget_ns,
                )?;
                if at_risk_window_ns >= budget {
                    return Err(PointClassValidationError::InvalidAtRiskWindow);
                }
                emits_every_interval
            }
            PointSamplingPolicy::OnChange { refresh } => match refresh {
                OnChangeRefreshPolicy::None => false,
                OnChangeRefreshPolicy::PeriodicReaffirmation {
                    interval_ns,
                    allowed_jitter_ns,
                    missed_intervals,
                    max_retry_budget_ns,
                    at_risk_window_ns,
                } => {
                    let budget = checked_deadline_budget(
                        interval_ns,
                        missed_intervals,
                        allowed_jitter_ns,
                        max_retry_budget_ns,
                    )?;
                    if at_risk_window_ns >= budget {
                        return Err(PointClassValidationError::InvalidAtRiskWindow);
                    }
                    false
                }
            },
            PointSamplingPolicy::EventDriven {
                subscription_lease_ns,
                at_risk_window_ns,
            } => {
                if let Some(lease_ns) = subscription_lease_ns {
                    if lease_ns == 0 {
                        return Err(PointClassValidationError::ZeroInterval);
                    }
                    if at_risk_window_ns >= lease_ns {
                        return Err(PointClassValidationError::InvalidAtRiskWindow);
                    }
                } else if at_risk_window_ns != 0 {
                    return Err(PointClassValidationError::InvalidAtRiskWindow);
                }
                false
            }
            PointSamplingPolicy::OnDemand {
                request_timeout_ns,
                max_retry_budget_ns,
            } => {
                if request_timeout_ns == 0 {
                    return Err(PointClassValidationError::ZeroInterval);
                }
                request_timeout_ns
                    .checked_add(max_retry_budget_ns)
                    .ok_or(PointClassValidationError::DeadlineArithmeticOverflow)?;
                false
            }
            PointSamplingPolicy::Aggregated {
                aggregation_window_ns,
                expected_publish_interval_ns,
                allowed_jitter_ns,
                missed_intervals,
                max_retry_budget_ns,
                at_risk_window_ns,
                emits_every_window,
                ..
            } => {
                if aggregation_window_ns == 0 {
                    return Err(PointClassValidationError::ZeroInterval);
                }
                let budget = checked_deadline_budget(
                    expected_publish_interval_ns,
                    missed_intervals,
                    allowed_jitter_ns,
                    max_retry_budget_ns,
                )?
                .checked_add(aggregation_window_ns)
                .ok_or(PointClassValidationError::DeadlineArithmeticOverflow)?;
                if at_risk_window_ns >= budget {
                    return Err(PointClassValidationError::InvalidAtRiskWindow);
                }
                emits_every_window
            }
        };

        if self.sequence_semantics == SequenceSemantics::ContiguousExpected
            && !contiguous_guaranteed
        {
            return Err(PointClassValidationError::InvalidSequenceSemantics);
        }
        Ok(())
    }
}

fn evaluate_deadline(
    now_monotonic_ns: u64,
    last_evidence_monotonic_ns: Option<u64>,
    timeout_ns: u64,
    at_risk_window_ns: u64,
    basis: FreshnessBasis,
) -> Result<FreshnessEvaluation, PointFreshnessError> {
    let Some(last_evidence) = last_evidence_monotonic_ns else {
        return Ok(FreshnessEvaluation::not_applicable());
    };
    if now_monotonic_ns < last_evidence {
        return Err(PointFreshnessError::MonotonicClockRegression);
    }
    let deadline = last_evidence
        .checked_add(timeout_ns)
        .ok_or(PointFreshnessError::DeadlineArithmeticOverflow)?;
    let age = now_monotonic_ns - last_evidence;
    let remaining = deadline.saturating_sub(now_monotonic_ns);
    let state = if now_monotonic_ns >= deadline {
        FreshnessState::Expired
    } else if remaining <= at_risk_window_ns {
        FreshnessState::AtRisk
    } else {
        FreshnessState::Fresh
    };
    Ok(FreshnessEvaluation {
        state,
        basis,
        age_ns: Some(age),
        remaining_ns: Some(remaining),
        deadline_monotonic_ns: Some(deadline),
    })
}

/// Evaluate only freshness evidence. This function never mutates PointValue
/// or EffectiveQuality; the Station Runtime owner applies the result atomically.
pub fn evaluate_point_freshness(
    class: &PointClassDescriptor,
    observation: FreshnessObservation,
    now_monotonic_ns: u64,
) -> Result<FreshnessEvaluation, PointFreshnessError> {
    class
        .validate()
        .map_err(PointFreshnessError::InvalidPointClass)?;

    match class.sampling {
        PointSamplingPolicy::Periodic {
            expected_interval_ns,
            allowed_jitter_ns,
            missed_intervals,
            max_retry_budget_ns,
            at_risk_window_ns,
            ..
        } => {
            let timeout = checked_deadline_budget(
                expected_interval_ns,
                missed_intervals,
                allowed_jitter_ns,
                max_retry_budget_ns,
            )
            .map_err(PointFreshnessError::InvalidPointClass)?;
            evaluate_deadline(
                now_monotonic_ns,
                observation.last_sample_monotonic_ns,
                timeout,
                at_risk_window_ns,
                FreshnessBasis::ReceiveTime,
            )
        }
        PointSamplingPolicy::OnChange { refresh } => match refresh {
            OnChangeRefreshPolicy::None => Ok(FreshnessEvaluation::not_applicable()),
            OnChangeRefreshPolicy::PeriodicReaffirmation {
                interval_ns,
                allowed_jitter_ns,
                missed_intervals,
                max_retry_budget_ns,
                at_risk_window_ns,
            } => {
                let timeout = checked_deadline_budget(
                    interval_ns,
                    missed_intervals,
                    allowed_jitter_ns,
                    max_retry_budget_ns,
                )
                .map_err(PointFreshnessError::InvalidPointClass)?;
                let last_evidence = match (
                    observation.last_sample_monotonic_ns,
                    observation.last_reaffirmation_monotonic_ns,
                ) {
                    (Some(sample), Some(reaffirmation)) => Some(max(sample, reaffirmation)),
                    (Some(sample), None) => Some(sample),
                    (None, Some(reaffirmation)) => Some(reaffirmation),
                    (None, None) => None,
                };
                evaluate_deadline(
                    now_monotonic_ns,
                    last_evidence,
                    timeout,
                    at_risk_window_ns,
                    FreshnessBasis::ReceiveTime,
                )
            }
        },
        PointSamplingPolicy::EventDriven {
            subscription_lease_ns,
            at_risk_window_ns,
        } => {
            if subscription_lease_ns.is_none() {
                return Ok(FreshnessEvaluation::not_applicable());
            }
            let Some(expiry) = observation.subscription_lease_expires_monotonic_ns else {
                return Ok(FreshnessEvaluation::not_applicable());
            };
            let state = if now_monotonic_ns >= expiry {
                FreshnessState::Expired
            } else if expiry - now_monotonic_ns <= at_risk_window_ns {
                FreshnessState::AtRisk
            } else {
                FreshnessState::Fresh
            };
            // The protocol/session owner supplies the absolute lease expiry;
            // this evaluator only compares it against the monotonic clock.
            Ok(FreshnessEvaluation {
                state,
                basis: FreshnessBasis::SubscriptionLease,
                age_ns: None,
                remaining_ns: Some(expiry.saturating_sub(now_monotonic_ns)),
                deadline_monotonic_ns: Some(expiry),
            })
        }
        PointSamplingPolicy::OnDemand { .. } => Ok(FreshnessEvaluation::not_applicable()),
        PointSamplingPolicy::Aggregated {
            aggregation_window_ns,
            expected_publish_interval_ns,
            allowed_jitter_ns,
            missed_intervals,
            max_retry_budget_ns,
            at_risk_window_ns,
            ..
        } => {
            let timeout = checked_deadline_budget(
                expected_publish_interval_ns,
                missed_intervals,
                allowed_jitter_ns,
                max_retry_budget_ns,
            )
            .map_err(PointFreshnessError::InvalidPointClass)?
            .checked_add(aggregation_window_ns)
            .ok_or(PointFreshnessError::DeadlineArithmeticOverflow)?;
            evaluate_deadline(
                now_monotonic_ns,
                observation.last_sample_monotonic_ns,
                timeout,
                at_risk_window_ns,
                FreshnessBasis::ReceiveTime,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn periodic_class(sequence_semantics: SequenceSemantics) -> PointClassDescriptor {
        PointClassDescriptor {
            class_id: "avic:periodic-analog".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics,
            sampling: PointSamplingPolicy::Periodic {
                expected_interval_ns: 1_000,
                allowed_jitter_ns: 100,
                missed_intervals: 2,
                max_retry_budget_ns: 100,
                at_risk_window_ns: 300,
                emits_every_interval: true,
            },
        }
    }

    #[test]
    fn periodic_freshness_transitions_fresh_at_risk_expired() {
        let class = periodic_class(SequenceSemantics::ContiguousExpected);
        let observation = FreshnessObservation {
            last_sample_monotonic_ns: Some(10_000),
            ..Default::default()
        };
        let fresh = evaluate_point_freshness(&class, observation, 10_500).unwrap();
        assert_eq!(fresh.state, FreshnessState::Fresh);
        assert_eq!(fresh.basis, FreshnessBasis::ReceiveTime);
        assert_eq!(fresh.deadline_monotonic_ns, Some(12_200));

        let at_risk = evaluate_point_freshness(&class, observation, 11_950).unwrap();
        assert_eq!(at_risk.state, FreshnessState::AtRisk);
        assert_eq!(at_risk.remaining_ns, Some(250));

        let expired = evaluate_point_freshness(&class, observation, 12_200).unwrap();
        assert_eq!(expired.state, FreshnessState::Expired);
        assert_eq!(expired.remaining_ns, Some(0));
    }

    #[test]
    fn periodic_without_first_sample_is_not_reported_as_communication_loss() {
        let class = periodic_class(SequenceSemantics::ContiguousExpected);
        let result = evaluate_point_freshness(&class, FreshnessObservation::default(), 99).unwrap();
        assert_eq!(result, FreshnessEvaluation::not_applicable());
    }

    #[test]
    fn on_change_without_reaffirmation_never_expires_from_silence() {
        let class = PointClassDescriptor {
            class_id: "avic:on-change".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::MonotonicOnly,
            sampling: PointSamplingPolicy::OnChange {
                refresh: OnChangeRefreshPolicy::None,
            },
        };
        let observation = FreshnessObservation {
            last_sample_monotonic_ns: Some(1),
            ..Default::default()
        };
        assert_eq!(
            evaluate_point_freshness(&class, observation, u64::MAX).unwrap(),
            FreshnessEvaluation::not_applicable()
        );
    }

    #[test]
    fn on_change_reaffirmation_refreshes_channel_evidence_without_changing_sample_time() {
        let class = PointClassDescriptor {
            class_id: "avic:on-change-refresh".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::MonotonicOnly,
            sampling: PointSamplingPolicy::OnChange {
                refresh: OnChangeRefreshPolicy::PeriodicReaffirmation {
                    interval_ns: 1_000,
                    allowed_jitter_ns: 100,
                    missed_intervals: 2,
                    max_retry_budget_ns: 100,
                    at_risk_window_ns: 300,
                },
            },
        };
        let observation = FreshnessObservation {
            last_sample_monotonic_ns: Some(1_000),
            last_reaffirmation_monotonic_ns: Some(5_000),
            ..Default::default()
        };
        let result = evaluate_point_freshness(&class, observation, 5_500).unwrap();
        assert_eq!(result.state, FreshnessState::Fresh);
        assert_eq!(result.age_ns, Some(500));
        assert_eq!(result.deadline_monotonic_ns, Some(7_200));
    }

    #[test]
    fn event_driven_healthy_subscription_does_not_expire_when_no_events_arrive() {
        let class = PointClassDescriptor {
            class_id: "avic:event".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::MonotonicOnly,
            sampling: PointSamplingPolicy::EventDriven {
                subscription_lease_ns: Some(10_000),
                at_risk_window_ns: 1_000,
            },
        };
        let observation = FreshnessObservation {
            subscription_lease_expires_monotonic_ns: Some(20_000),
            ..Default::default()
        };
        let result = evaluate_point_freshness(&class, observation, 15_000).unwrap();
        assert_eq!(result.state, FreshnessState::Fresh);
        assert_eq!(result.basis, FreshnessBasis::SubscriptionLease);
    }

    #[test]
    fn event_driven_subscription_lease_expires_only_at_lease_deadline() {
        let class = PointClassDescriptor {
            class_id: "avic:event-lease".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::MonotonicOnly,
            sampling: PointSamplingPolicy::EventDriven {
                subscription_lease_ns: Some(10_000),
                at_risk_window_ns: 1_000,
            },
        };
        let observation = FreshnessObservation {
            subscription_lease_expires_monotonic_ns: Some(20_000),
            ..Default::default()
        };
        let result = evaluate_point_freshness(&class, observation, 20_000).unwrap();
        assert_eq!(result.state, FreshnessState::Expired);
        assert_eq!(result.remaining_ns, Some(0));
    }

    #[test]
    fn event_driven_without_subscription_lease_is_not_expired_by_silence() {
        let class = PointClassDescriptor {
            class_id: "avic:event-no-lease".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::MonotonicOnly,
            sampling: PointSamplingPolicy::EventDriven {
                subscription_lease_ns: None,
                at_risk_window_ns: 0,
            },
        };
        let observation = FreshnessObservation {
            last_sample_monotonic_ns: Some(1),
            ..Default::default()
        };
        assert_eq!(
            evaluate_point_freshness(&class, observation, u64::MAX).unwrap(),
            FreshnessEvaluation::not_applicable()
        );
    }

    #[test]
    fn on_demand_idle_state_is_not_a_freshness_failure() {
        let class = PointClassDescriptor {
            class_id: "avic:on-demand".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::MonotonicOnly,
            sampling: PointSamplingPolicy::OnDemand {
                request_timeout_ns: 5_000,
                max_retry_budget_ns: 1_000,
            },
        };
        let observation = FreshnessObservation {
            last_sample_monotonic_ns: Some(1),
            ..Default::default()
        };
        assert_eq!(
            evaluate_point_freshness(&class, observation, u64::MAX).unwrap(),
            FreshnessEvaluation::not_applicable()
        );
    }

    #[test]
    fn aggregated_freshness_includes_aggregation_window_and_publish_cadence() {
        let class = PointClassDescriptor {
            class_id: "avic:aggregate".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::ContiguousExpected,
            sampling: PointSamplingPolicy::Aggregated {
                aggregation_window_ns: 500,
                expected_publish_interval_ns: 1_000,
                allowed_jitter_ns: 100,
                missed_intervals: 2,
                max_retry_budget_ns: 100,
                at_risk_window_ns: 300,
                emits_every_window: true,
                partial_window_policy: PartialWindowPolicy::AcceptWithUncertain,
            },
        };
        let observation = FreshnessObservation {
            last_sample_monotonic_ns: Some(10_000),
            ..Default::default()
        };
        let result = evaluate_point_freshness(&class, observation, 12_000).unwrap();
        assert_eq!(result.deadline_monotonic_ns, Some(12_700));
        assert_eq!(result.state, FreshnessState::Fresh);
    }

    #[test]
    fn contiguous_point_sequence_requires_explicit_every_interval_emission() {
        let mut class = periodic_class(SequenceSemantics::ContiguousExpected);
        if let PointSamplingPolicy::Periodic {
            emits_every_interval,
            ..
        } = &mut class.sampling
        {
            *emits_every_interval = false;
        }
        assert_eq!(
            class.validate(),
            Err(PointClassValidationError::InvalidSequenceSemantics)
        );
    }

    #[test]
    fn on_change_cannot_claim_contiguous_expected_sequence() {
        let class = PointClassDescriptor {
            class_id: "avic:on-change-invalid-sequence".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::ContiguousExpected,
            sampling: PointSamplingPolicy::OnChange {
                refresh: OnChangeRefreshPolicy::None,
            },
        };
        assert_eq!(
            class.validate(),
            Err(PointClassValidationError::InvalidSequenceSemantics)
        );
    }

    #[test]
    fn zero_period_and_zero_missed_intervals_fail_closed() {
        let mut class = periodic_class(SequenceSemantics::MonotonicOnly);
        if let PointSamplingPolicy::Periodic {
            expected_interval_ns,
            ..
        } = &mut class.sampling
        {
            *expected_interval_ns = 0;
        }
        assert_eq!(
            class.validate(),
            Err(PointClassValidationError::ZeroInterval)
        );

        let mut class = periodic_class(SequenceSemantics::MonotonicOnly);
        if let PointSamplingPolicy::Periodic {
            missed_intervals, ..
        } = &mut class.sampling
        {
            *missed_intervals = 0;
        }
        assert_eq!(
            class.validate(),
            Err(PointClassValidationError::ZeroMissedIntervals)
        );
    }

    #[test]
    fn deadline_arithmetic_overflow_is_rejected() {
        let class = PointClassDescriptor {
            class_id: "avic:overflow".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::MonotonicOnly,
            sampling: PointSamplingPolicy::Periodic {
                expected_interval_ns: u64::MAX,
                allowed_jitter_ns: 1,
                missed_intervals: 2,
                max_retry_budget_ns: 1,
                at_risk_window_ns: 0,
                emits_every_interval: false,
            },
        };
        assert_eq!(
            class.validate(),
            Err(PointClassValidationError::DeadlineArithmeticOverflow)
        );
    }

    #[test]
    fn monotonic_clock_regression_is_rejected() {
        let class = periodic_class(SequenceSemantics::ContiguousExpected);
        let observation = FreshnessObservation {
            last_sample_monotonic_ns: Some(10_000),
            ..Default::default()
        };
        assert_eq!(
            evaluate_point_freshness(&class, observation, 9_999),
            Err(PointFreshnessError::MonotonicClockRegression)
        );
    }

    #[test]
    fn class_identity_must_be_valid_and_versioned() {
        let mut class = periodic_class(SequenceSemantics::MonotonicOnly);
        class.class_id = " ".to_owned();
        assert_eq!(
            class.validate(),
            Err(PointClassValidationError::InvalidClassId)
        );
        class.class_id = "avic:periodic".to_owned();
        class.class_version.clear();
        assert_eq!(
            class.validate(),
            Err(PointClassValidationError::InvalidClassVersion)
        );
    }
}

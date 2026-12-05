//! Per-dependency Generation warm-up and Startup Grace policy primitives.
//!
//! This module is deterministic and uses caller-supplied monotonic nanoseconds.
//! It does not schedule timers, execute commands, or mutate alarm journals;
//! Station Runtime integration must apply its decisions atomically.

use crate::point_value_v2::EffectiveQuality;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupDependencyPolicy {
    pub dependency_id: String,
    pub required: bool,
    pub freshness_limit_ns: u64,
    pub grace_period_ns: u64,
    /// Only these explicitly named transient startup diagnostics may be hidden.
    pub suppressible_transient_codes: BTreeSet<String>,
}

impl StartupDependencyPolicy {
    pub fn validate(&self) -> Result<(), StartupGraceError> {
        if self.dependency_id.trim().is_empty()
            || self.dependency_id.len() > 128
            || self
                .dependency_id
                .bytes()
                .any(|byte| byte.is_ascii_control())
            || self.freshness_limit_ns == 0
            || self.grace_period_ns > 86_400_000_000_000
            || self.suppressible_transient_codes.iter().any(|code| {
                code.trim().is_empty()
                    || code.len() > 128
                    || code.bytes().any(|byte| byte.is_ascii_control())
            })
        {
            return Err(StartupGraceError::InvalidPolicy);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DependencyReadiness {
    WaitingForFirstValidSample,
    Ready,
    Uncertain,
    Stale,
    Bad,
    TimedOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenerationWarmupState {
    Warming,
    Ready,
    Degraded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupDiagnosticClass {
    TransientStartup,
    CommunicationFailure,
    HardwareFault,
    SafetyInterlock,
    CriticalAlarm,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandAdmission {
    pub allowed: bool,
    pub blocked_dependencies: Vec<(String, DependencyReadiness)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupGraceError {
    InvalidPolicy,
    InvalidGeneration,
    GenerationMismatch { expected: u64, received: u64 },
    GenerationMustIncrease { current: u64, requested: u64 },
    DuplicateDependency(String),
    UnknownDependency(String),
    InvalidMonotonicTime,
    OutOfOrderSample,
    EmptyCommandDependencySet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DependencyTracker {
    policy: StartupDependencyPolicy,
    readiness: DependencyReadiness,
    grace_deadline_ns: u64,
    last_good_sample_ns: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupGraceCoordinator {
    generation: u64,
    started_monotonic_ns: u64,
    dependencies: BTreeMap<String, DependencyTracker>,
}

impl StartupGraceCoordinator {
    pub fn new(
        generation: u64,
        started_monotonic_ns: u64,
        policies: impl IntoIterator<Item = StartupDependencyPolicy>,
    ) -> Result<Self, StartupGraceError> {
        if generation == 0 {
            return Err(StartupGraceError::InvalidGeneration);
        }
        let mut dependencies = BTreeMap::new();
        for policy in policies {
            policy.validate()?;
            let deadline = started_monotonic_ns
                .checked_add(policy.grace_period_ns)
                .ok_or(StartupGraceError::InvalidMonotonicTime)?;
            let id = policy.dependency_id.clone();
            if dependencies
                .insert(
                    id.clone(),
                    DependencyTracker {
                        policy,
                        readiness: DependencyReadiness::WaitingForFirstValidSample,
                        grace_deadline_ns: deadline,
                        last_good_sample_ns: None,
                    },
                )
                .is_some()
            {
                return Err(StartupGraceError::DuplicateDependency(id));
            }
        }
        if dependencies.is_empty() {
            return Err(StartupGraceError::InvalidPolicy);
        }
        Ok(Self {
            generation,
            started_monotonic_ns,
            dependencies,
        })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn started_monotonic_ns(&self) -> u64 {
        self.started_monotonic_ns
    }

    pub fn dependency_readiness(
        &self,
        dependency_id: &str,
    ) -> Result<DependencyReadiness, StartupGraceError> {
        self.dependencies
            .get(dependency_id)
            .map(|tracker| tracker.readiness)
            .ok_or_else(|| StartupGraceError::UnknownDependency(dependency_id.to_owned()))
    }

    /// A sample is accepted for readiness only when its Generation matches and
    /// its monotonic timestamp is not in the future or outside the freshness budget.
    pub fn observe_sample(
        &mut self,
        dependency_id: &str,
        generation: u64,
        quality: EffectiveQuality,
        sample_monotonic_ns: u64,
        now_monotonic_ns: u64,
    ) -> Result<DependencyReadiness, StartupGraceError> {
        if generation != self.generation {
            return Err(StartupGraceError::GenerationMismatch {
                expected: self.generation,
                received: generation,
            });
        }
        if now_monotonic_ns < self.started_monotonic_ns
            || sample_monotonic_ns < self.started_monotonic_ns
            || sample_monotonic_ns > now_monotonic_ns
        {
            return Err(StartupGraceError::InvalidMonotonicTime);
        }
        let tracker = self
            .dependencies
            .get_mut(dependency_id)
            .ok_or_else(|| StartupGraceError::UnknownDependency(dependency_id.to_owned()))?;
        if tracker
            .last_good_sample_ns
            .is_some_and(|last_good| sample_monotonic_ns < last_good)
        {
            return Err(StartupGraceError::OutOfOrderSample);
        }
        let age = now_monotonic_ns - sample_monotonic_ns;
        tracker.readiness = if age > tracker.policy.freshness_limit_ns {
            DependencyReadiness::Stale
        } else {
            match quality {
                EffectiveQuality::Good => {
                    tracker.last_good_sample_ns = Some(sample_monotonic_ns);
                    DependencyReadiness::Ready
                }
                EffectiveQuality::Uncertain => DependencyReadiness::Uncertain,
                EffectiveQuality::Bad => DependencyReadiness::Bad,
                EffectiveQuality::CommLost => DependencyReadiness::Stale,
            }
        };
        Ok(tracker.readiness)
    }

    /// Advance deadlines using monotonic time only. Wall-clock/NTP changes cannot
    /// extend startup grace or freshness windows.
    pub fn tick(&mut self, now_monotonic_ns: u64) -> Result<(), StartupGraceError> {
        if now_monotonic_ns < self.started_monotonic_ns {
            return Err(StartupGraceError::InvalidMonotonicTime);
        }
        for tracker in self.dependencies.values_mut() {
            match tracker.readiness {
                DependencyReadiness::WaitingForFirstValidSample
                    if now_monotonic_ns >= tracker.grace_deadline_ns =>
                {
                    tracker.readiness = DependencyReadiness::TimedOut;
                }
                DependencyReadiness::Ready => {
                    if let Some(last_good) = tracker.last_good_sample_ns {
                        let expiry = last_good
                            .checked_add(tracker.policy.freshness_limit_ns)
                            .ok_or(StartupGraceError::InvalidMonotonicTime)?;
                        if now_monotonic_ns > expiry {
                            tracker.readiness = DependencyReadiness::Stale;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn generation_state(&self) -> GenerationWarmupState {
        let required_waiting = self.dependencies.values().any(|tracker| {
            tracker.policy.required
                && tracker.readiness == DependencyReadiness::WaitingForFirstValidSample
        });
        if required_waiting {
            return GenerationWarmupState::Warming;
        }
        let all_ready = self
            .dependencies
            .values()
            .all(|tracker| tracker.readiness == DependencyReadiness::Ready);
        if all_ready {
            GenerationWarmupState::Ready
        } else {
            GenerationWarmupState::Degraded
        }
    }

    /// No deferred command queue is created here. A caller must reject a command
    /// while any declared dependency is not READY and require a fresh Command ID
    /// if the operator/control source chooses to submit again later.
    pub fn command_admission(
        &self,
        dependency_ids: &[String],
    ) -> Result<CommandAdmission, StartupGraceError> {
        if dependency_ids.is_empty() {
            return Err(StartupGraceError::EmptyCommandDependencySet);
        }
        let mut blocked = Vec::new();
        for dependency_id in dependency_ids {
            let tracker = self
                .dependencies
                .get(dependency_id)
                .ok_or_else(|| StartupGraceError::UnknownDependency(dependency_id.clone()))?;
            if tracker.readiness != DependencyReadiness::Ready {
                blocked.push((dependency_id.clone(), tracker.readiness));
            }
        }
        Ok(CommandAdmission {
            allowed: blocked.is_empty(),
            blocked_dependencies: blocked,
        })
    }

    /// Critical, communication, hardware and interlock diagnostics are never
    /// suppressible. Only explicitly listed TransientStartup codes are eligible.
    pub fn should_suppress_alarm(
        &self,
        dependency_id: &str,
        diagnostic_code: &str,
        diagnostic_class: StartupDiagnosticClass,
        now_monotonic_ns: u64,
    ) -> Result<bool, StartupGraceError> {
        if now_monotonic_ns < self.started_monotonic_ns {
            return Err(StartupGraceError::InvalidMonotonicTime);
        }
        let tracker = self
            .dependencies
            .get(dependency_id)
            .ok_or_else(|| StartupGraceError::UnknownDependency(dependency_id.to_owned()))?;
        if diagnostic_class != StartupDiagnosticClass::TransientStartup
            || tracker.readiness == DependencyReadiness::Ready
            || now_monotonic_ns >= tracker.grace_deadline_ns
        {
            return Ok(false);
        }
        Ok(tracker
            .policy
            .suppressible_transient_codes
            .contains(diagnostic_code))
    }

    pub fn reset_generation(
        &mut self,
        generation: u64,
        started_monotonic_ns: u64,
    ) -> Result<(), StartupGraceError> {
        if started_monotonic_ns < self.started_monotonic_ns {
            return Err(StartupGraceError::InvalidMonotonicTime);
        }
        if generation <= self.generation {
            return Err(StartupGraceError::GenerationMustIncrease {
                current: self.generation,
                requested: generation,
            });
        }
        let policies = self
            .dependencies
            .values()
            .map(|tracker| tracker.policy.clone())
            .collect::<Vec<_>>();
        *self = Self::new(generation, started_monotonic_ns, policies)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(id: &str, required: bool) -> StartupDependencyPolicy {
        StartupDependencyPolicy {
            dependency_id: id.into(),
            required,
            freshness_limit_ns: 100,
            grace_period_ns: 50,
            suppressible_transient_codes: ["STARTUP_PENDING".to_owned()].into_iter().collect(),
        }
    }

    fn coordinator() -> StartupGraceCoordinator {
        StartupGraceCoordinator::new(
            7,
            1_000,
            [policy("supply_temp", true), policy("optional_vfd", false)],
        )
        .unwrap()
    }

    #[test]
    fn required_dependencies_hold_generation_in_warming_and_inhibit_commands() {
        let coordinator = coordinator();
        assert_eq!(
            coordinator.generation_state(),
            GenerationWarmupState::Warming
        );
        let admission = coordinator
            .command_admission(&["supply_temp".into()])
            .unwrap();
        assert!(!admission.allowed);
        assert_eq!(
            admission.blocked_dependencies,
            vec![(
                "supply_temp".into(),
                DependencyReadiness::WaitingForFirstValidSample
            )]
        );
    }

    #[test]
    fn only_fresh_good_sample_marks_dependency_ready() {
        let mut coordinator = coordinator();
        assert_eq!(
            coordinator
                .observe_sample("supply_temp", 7, EffectiveQuality::Good, 1_010, 1_020)
                .unwrap(),
            DependencyReadiness::Ready
        );
        assert!(
            coordinator
                .command_admission(&["supply_temp".into()])
                .unwrap()
                .allowed
        );
    }

    #[test]
    fn stale_uncertain_bad_and_comm_lost_never_become_ready() {
        let cases = [
            (EffectiveQuality::Uncertain, DependencyReadiness::Uncertain),
            (EffectiveQuality::Bad, DependencyReadiness::Bad),
            (EffectiveQuality::CommLost, DependencyReadiness::Stale),
        ];
        for (quality, expected) in cases {
            let mut coordinator = coordinator();
            assert_eq!(
                coordinator
                    .observe_sample("supply_temp", 7, quality, 1_010, 1_020)
                    .unwrap(),
                expected
            );
        }
        let mut coordinator = coordinator();
        assert_eq!(
            coordinator
                .observe_sample("supply_temp", 7, EffectiveQuality::Good, 1_000, 1_200)
                .unwrap(),
            DependencyReadiness::Stale
        );
    }

    #[test]
    fn required_timeout_degrades_generation_and_never_promotes_good() {
        let mut coordinator = coordinator();
        coordinator.tick(1_050).unwrap();
        assert_eq!(
            coordinator.dependency_readiness("supply_temp").unwrap(),
            DependencyReadiness::TimedOut
        );
        assert_eq!(
            coordinator.generation_state(),
            GenerationWarmupState::Degraded
        );
    }

    #[test]
    fn optional_dependency_does_not_block_independent_command_dependencies() {
        let mut coordinator = coordinator();
        coordinator
            .observe_sample("supply_temp", 7, EffectiveQuality::Good, 1_010, 1_020)
            .unwrap();
        let independent = coordinator
            .command_admission(&["supply_temp".into()])
            .unwrap();
        let dependent = coordinator
            .command_admission(&["supply_temp".into(), "optional_vfd".into()])
            .unwrap();
        assert!(independent.allowed);
        assert!(!dependent.allowed);
        assert_eq!(
            coordinator.generation_state(),
            GenerationWarmupState::Degraded
        );
    }

    #[test]
    fn only_explicit_transient_startup_alarm_is_suppressed() {
        let coordinator = coordinator();
        assert!(coordinator
            .should_suppress_alarm(
                "supply_temp",
                "STARTUP_PENDING",
                StartupDiagnosticClass::TransientStartup,
                1_010,
            )
            .unwrap());
        for class in [
            StartupDiagnosticClass::CommunicationFailure,
            StartupDiagnosticClass::HardwareFault,
            StartupDiagnosticClass::SafetyInterlock,
            StartupDiagnosticClass::CriticalAlarm,
        ] {
            assert!(!coordinator
                .should_suppress_alarm("supply_temp", "STARTUP_PENDING", class, 1_010)
                .unwrap());
        }
        assert!(!coordinator
            .should_suppress_alarm(
                "supply_temp",
                "UNLISTED_DIAGNOSTIC",
                StartupDiagnosticClass::TransientStartup,
                1_010,
            )
            .unwrap());
        assert!(!coordinator
            .should_suppress_alarm(
                "supply_temp",
                "STARTUP_PENDING",
                StartupDiagnosticClass::TransientStartup,
                1_050,
            )
            .unwrap());
    }

    #[test]
    fn old_generation_and_future_samples_are_rejected() {
        let mut coordinator = coordinator();
        assert_eq!(
            coordinator.observe_sample("supply_temp", 6, EffectiveQuality::Good, 1_010, 1_020),
            Err(StartupGraceError::GenerationMismatch {
                expected: 7,
                received: 6
            })
        );
        assert_eq!(
            coordinator.observe_sample("supply_temp", 7, EffectiveQuality::Good, 1_030, 1_020),
            Err(StartupGraceError::InvalidMonotonicTime)
        );
    }

    #[test]
    fn freshness_expiry_moves_ready_dependency_to_stale() {
        let mut coordinator = coordinator();
        coordinator
            .observe_sample("supply_temp", 7, EffectiveQuality::Good, 1_010, 1_020)
            .unwrap();
        coordinator.tick(1_111).unwrap();
        assert_eq!(
            coordinator.dependency_readiness("supply_temp").unwrap(),
            DependencyReadiness::Stale
        );
    }

    #[test]
    fn older_good_sample_cannot_refresh_a_dependency() {
        let mut coordinator = coordinator();
        coordinator
            .observe_sample("supply_temp", 7, EffectiveQuality::Good, 1_020, 1_030)
            .unwrap();
        assert_eq!(
            coordinator.observe_sample("supply_temp", 7, EffectiveQuality::Good, 1_010, 1_040),
            Err(StartupGraceError::OutOfOrderSample)
        );
    }

    #[test]
    fn generation_reset_requires_strictly_increasing_generation() {
        let mut coordinator = coordinator();
        assert!(matches!(
            coordinator.reset_generation(7, 2_000),
            Err(StartupGraceError::GenerationMustIncrease { .. })
        ));
        coordinator.reset_generation(8, 2_000).unwrap();
        assert_eq!(coordinator.generation(), 8);
        assert_eq!(
            coordinator.generation_state(),
            GenerationWarmupState::Warming
        );
    }
}

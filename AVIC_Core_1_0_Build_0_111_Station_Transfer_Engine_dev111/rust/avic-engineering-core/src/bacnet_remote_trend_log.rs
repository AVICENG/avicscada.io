//! Niagara BBacnetTrendLogRemoteExt lifecycle port.
//!
//! Station owns remote TrendLog configuration, COV/polling policy, renewal,
//! generation fencing, stop semantics and archive admission. The BACnet Worker
//! owns SubscribeCOV/ReadRange wire encoding and returns typed records.
//! This module deliberately does not dispatch worker commands or claim that
//! an archive append succeeded: callers must persist each admitted batch
//! before advancing their durable cursor.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};

pub const BACNET_TREND_LOG_OBJECT_TYPE: u16 = 20;
pub const BACNET_TREND_LOG_MULTIPLE_OBJECT_TYPE: u16 = 27;
pub const PROP_LOG_DEVICE_OBJECT_PROPERTY: u32 = 132;
pub const PROP_LOG_BUFFER: u32 = 131;
pub const PROP_RECORD_COUNT: u32 = 141;
pub const PROP_TOTAL_RECORD_COUNT: u32 = 145;
pub const PROP_LOG_INTERVAL: u32 = 134;
pub const PROP_LOGGING_TYPE: u32 = 130;
pub const MAX_TREND_LOG_ID_BYTES: usize = 512;
pub const MAX_TREND_LOG_RECORD_DIGESTS: usize = 16_384;
pub const DEFAULT_COV_RENEWAL_MARGIN_MS: u64 = 5_000;
pub const MIN_POLL_INTERVAL_MS: u64 = 250;
pub const MAX_POLL_INTERVAL_MS: u64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendLogKind {
    TrendLog,
    TrendLogMultiple,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendLogPhase {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendLogAcquisition {
    Cov,
    Polling,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogRemoteConfig {
    pub history_id: String,
    pub device_instance: u32,
    pub object_type: u16,
    pub object_instance: u32,
    pub station_generation: u64,
    pub cov_supported: bool,
    /// Requested COV lifetime in seconds; zero selects the Niagara default.
    pub cov_lifetime_seconds: u32,
    /// Used when COV is unsupported or renewal fails.
    pub poll_interval_ms: u64,
    pub change_tolerance: Option<String>,
    pub active_period_start: Option<String>,
    pub active_period_end: Option<String>,
    pub logging_type: Option<u32>,
    pub log_interval: Option<u32>,
    pub total_record_count: Option<u64>,
    pub record_count: Option<u64>,
}

impl TrendLogRemoteConfig {
    pub fn validate(&self) -> Result<(), TrendLogError> {
        if self.history_id.trim().is_empty()
            || self.history_id.len() > MAX_TREND_LOG_ID_BYTES
            || self.device_instance > 4_194_302
            || self.object_instance > 4_194_302
            || self.station_generation == 0
            || !matches!(
                self.object_type,
                BACNET_TREND_LOG_OBJECT_TYPE | BACNET_TREND_LOG_MULTIPLE_OBJECT_TYPE
            )
            || !(MIN_POLL_INTERVAL_MS..=MAX_POLL_INTERVAL_MS).contains(&self.poll_interval_ms)
            || self.cov_lifetime_seconds > 86_400
            || self
                .change_tolerance
                .as_ref()
                .is_some_and(|v| v.len() > 128)
            || self
                .active_period_start
                .as_ref()
                .is_some_and(|v| v.len() > 128)
            || self
                .active_period_end
                .as_ref()
                .is_some_and(|v| v.len() > 128)
            || self.total_record_count.is_some_and(|v| v > u32::MAX as u64)
            || self.record_count.is_some_and(|v| v > u32::MAX as u64)
        {
            return Err(TrendLogError::InvalidConfig);
        }
        if self.object_type == BACNET_TREND_LOG_OBJECT_TYPE && self.object_instance > 4_194_302 {
            return Err(TrendLogError::InvalidConfig);
        }
        Ok(())
    }

    pub fn kind(&self) -> TrendLogKind {
        if self.object_type == BACNET_TREND_LOG_MULTIPLE_OBJECT_TYPE {
            TrendLogKind::TrendLogMultiple
        } else {
            TrendLogKind::TrendLog
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogStartPlan {
    pub generation: u64,
    pub acquisition: TrendLogAcquisition,
    pub cov_lifetime_seconds: Option<u32>,
    pub poll_interval_ms: Option<u64>,
    pub read_log_device_object_property: bool,
    pub read_log_interval_and_logging_type: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogCovSubscription {
    pub process_identifier: u32,
    pub lifetime_seconds: u32,
    pub confirmed: bool,
    pub expires_at_ms: u64,
    pub renewal_due_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogRecordEnvelope {
    pub generation: u64,
    pub sequence_number: Option<u64>,
    pub timestamp: String,
    /// Typed LogDatum encoded by the Worker without flattening its BACnet CHOICE.
    pub encoded_value: Vec<u8>,
    pub status_flags: u8,
    pub digest: String,
}

impl TrendLogRecordEnvelope {
    pub fn validate(&self) -> Result<(), TrendLogError> {
        if self.generation == 0
            || self
                .sequence_number
                .is_some_and(|v| v == 0 || v > u32::MAX as u64)
            || self.timestamp.is_empty()
            || self.timestamp.len() > 128
            || self.encoded_value.len() > 65_536
            || self.status_flags & !0x0f != 0
            || self.digest.is_empty()
            || self.digest.len() > 256
        {
            return Err(TrendLogError::InvalidRecord);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrendLogRemoteRuntime {
    pub config: TrendLogRemoteConfig,
    pub phase: TrendLogPhase,
    pub acquisition: Option<TrendLogAcquisition>,
    pub generation: u64,
    pub lifecycle_revision: u64,
    pub subscription: Option<TrendLogCovSubscription>,
    pub last_committed_sequence: Option<u64>,
    pub last_poll_due_at_ms: Option<u64>,
    pub accepted_record_digests: BTreeSet<String>,
    pub accepted_digest_order: VecDeque<String>,
    pub pending_record_digests: std::collections::BTreeMap<String, Option<u64>>,
    pub failure: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrendLogError {
    InvalidConfig,
    InvalidGeneration,
    InvalidRecord,
    WrongPhase,
    StaleGeneration,
    StaleRevision,
    InvalidSubscription,
    SubscriptionExpired,
    DigestCapacity,
    DuplicateRecord,
    CounterOverflow,
}

impl TrendLogRemoteRuntime {
    pub fn new(config: TrendLogRemoteConfig) -> Result<Self, TrendLogError> {
        config.validate()?;
        let generation = config.station_generation;
        Ok(Self {
            config,
            phase: TrendLogPhase::Stopped,
            acquisition: None,
            generation,
            lifecycle_revision: 1,
            subscription: None,
            last_committed_sequence: None,
            last_poll_due_at_ms: None,
            accepted_record_digests: BTreeSet::new(),
            accepted_digest_order: VecDeque::new(),
            pending_record_digests: std::collections::BTreeMap::new(),
            failure: None,
        })
    }

    /// Begin Niagara remote-extension activation. COV is preferred only when
    /// the device advertised support; otherwise the first poll is scheduled.
    pub fn start(
        &mut self,
        expected_revision: u64,
        now_ms: u64,
    ) -> Result<TrendLogStartPlan, TrendLogError> {
        self.check_revision(expected_revision)?;
        if !matches!(self.phase, TrendLogPhase::Stopped | TrendLogPhase::Failed) {
            return Err(TrendLogError::WrongPhase);
        }
        self.bump_revision()?;
        self.failure = None;
        self.subscription = None;
        self.accepted_record_digests.clear();
        self.accepted_digest_order.clear();
        self.pending_record_digests.clear();
        let acquisition = if self.config.cov_supported {
            TrendLogAcquisition::Cov
        } else {
            TrendLogAcquisition::Polling
        };
        self.acquisition = Some(acquisition);
        self.phase = TrendLogPhase::Starting;
        self.last_poll_due_at_ms = (acquisition == TrendLogAcquisition::Polling)
            .then_some(now_ms.saturating_add(self.config.poll_interval_ms));
        Ok(TrendLogStartPlan {
            generation: self.generation,
            acquisition,
            cov_lifetime_seconds: (acquisition == TrendLogAcquisition::Cov).then_some(
                if self.config.cov_lifetime_seconds == 0 {
                    600
                } else {
                    self.config.cov_lifetime_seconds
                },
            ),
            poll_interval_ms: (acquisition == TrendLogAcquisition::Polling)
                .then_some(self.config.poll_interval_ms),
            read_log_device_object_property: true,
            read_log_interval_and_logging_type: true,
        })
    }

    /// Mark the remote extension active only after the first subscription ACK
    /// or a successful initial poll has been correlated by the caller.
    pub fn confirm_started(
        &mut self,
        generation: u64,
        now_ms: u64,
        process_identifier: Option<u32>,
    ) -> Result<(), TrendLogError> {
        self.check_generation(generation)?;
        if self.phase != TrendLogPhase::Starting {
            return Err(TrendLogError::WrongPhase);
        }
        match self.acquisition.ok_or(TrendLogError::WrongPhase)? {
            TrendLogAcquisition::Cov => {
                let pid = process_identifier.ok_or(TrendLogError::InvalidSubscription)?;
                let lifetime = if self.config.cov_lifetime_seconds == 0 {
                    600
                } else {
                    self.config.cov_lifetime_seconds
                };
                if lifetime == 0 {
                    return Err(TrendLogError::InvalidSubscription);
                }
                let lifetime_ms = u64::from(lifetime)
                    .checked_mul(1_000)
                    .ok_or(TrendLogError::CounterOverflow)?;
                let expires = now_ms
                    .checked_add(lifetime_ms)
                    .ok_or(TrendLogError::CounterOverflow)?;
                let renew =
                    expires.saturating_sub(DEFAULT_COV_RENEWAL_MARGIN_MS.min(lifetime_ms / 2));
                self.subscription = Some(TrendLogCovSubscription {
                    process_identifier: pid,
                    lifetime_seconds: lifetime,
                    confirmed: true,
                    expires_at_ms: expires,
                    renewal_due_at_ms: renew,
                });
            }
            TrendLogAcquisition::Polling => {
                self.last_poll_due_at_ms =
                    Some(now_ms.saturating_add(self.config.poll_interval_ms));
            }
        }
        self.phase = TrendLogPhase::Running;
        Ok(())
    }

    pub fn cov_renewal_due(&self, generation: u64, now_ms: u64) -> Result<bool, TrendLogError> {
        self.check_generation(generation)?;
        if self.phase != TrendLogPhase::Running {
            return Err(TrendLogError::WrongPhase);
        }
        let sub = self
            .subscription
            .as_ref()
            .ok_or(TrendLogError::InvalidSubscription)?;
        Ok(now_ms >= sub.renewal_due_at_ms)
    }

    /// Renew only the currently-owned subscription. The caller sends the
    /// returned process ID/lifetime through the BACnet Worker and then records
    /// its correlated result with renew_result().
    pub fn renewal_request(
        &self,
        generation: u64,
        now_ms: u64,
    ) -> Result<(u32, u32), TrendLogError> {
        self.check_generation(generation)?;
        let sub = self
            .subscription
            .as_ref()
            .ok_or(TrendLogError::InvalidSubscription)?;
        if self.phase != TrendLogPhase::Running || now_ms < sub.renewal_due_at_ms {
            return Err(TrendLogError::WrongPhase);
        }
        if now_ms >= sub.expires_at_ms {
            return Err(TrendLogError::SubscriptionExpired);
        }
        Ok((sub.process_identifier, sub.lifetime_seconds))
    }

    /// A failed renewal falls back to polling rather than silently losing
    /// history. The old subscription is invalidated before polling is enabled.
    pub fn renewal_result(
        &mut self,
        generation: u64,
        process_identifier: u32,
        now_ms: u64,
        renewed: bool,
    ) -> Result<(), TrendLogError> {
        self.check_generation(generation)?;
        if self.phase != TrendLogPhase::Running
            || self.acquisition != Some(TrendLogAcquisition::Cov)
        {
            return Err(TrendLogError::WrongPhase);
        }
        if renewed {
            let sub = self
                .subscription
                .as_mut()
                .ok_or(TrendLogError::InvalidSubscription)?;
            if sub.process_identifier != process_identifier {
                return Err(TrendLogError::InvalidSubscription);
            }
            let lifetime_ms = u64::from(sub.lifetime_seconds)
                .checked_mul(1_000)
                .ok_or(TrendLogError::CounterOverflow)?;
            sub.expires_at_ms = now_ms
                .checked_add(lifetime_ms)
                .ok_or(TrendLogError::CounterOverflow)?;
            sub.renewal_due_at_ms = sub
                .expires_at_ms
                .saturating_sub(DEFAULT_COV_RENEWAL_MARGIN_MS.min(lifetime_ms / 2));
        } else {
            let sub = self
                .subscription
                .as_ref()
                .ok_or(TrendLogError::InvalidSubscription)?;
            if sub.process_identifier != process_identifier {
                return Err(TrendLogError::InvalidSubscription);
            }
            self.subscription = None;
            self.acquisition = Some(TrendLogAcquisition::Polling);
            self.last_poll_due_at_ms = Some(now_ms);
        }
        Ok(())
    }

    pub fn poll_due(&self, generation: u64, now_ms: u64) -> Result<bool, TrendLogError> {
        self.check_generation(generation)?;
        if self.phase != TrendLogPhase::Running
            || self.acquisition != Some(TrendLogAcquisition::Polling)
        {
            return Err(TrendLogError::WrongPhase);
        }
        Ok(self.last_poll_due_at_ms.is_some_and(|due| now_ms >= due))
    }

    pub fn confirm_poll(
        &mut self,
        generation: u64,
        now_ms: u64,
        success: bool,
    ) -> Result<(), TrendLogError> {
        self.check_generation(generation)?;
        if self.phase != TrendLogPhase::Running
            || self.acquisition != Some(TrendLogAcquisition::Polling)
        {
            return Err(TrendLogError::WrongPhase);
        }
        self.last_poll_due_at_ms = Some(now_ms.saturating_add(self.config.poll_interval_ms));
        if !success {
            self.failure = Some("poll_failed".into());
        }
        Ok(())
    }

    /// Admission only. Archive persistence must complete before the caller
    /// updates its durable import cursor/sequence.
    pub fn admit_record(&mut self, record: &TrendLogRecordEnvelope) -> Result<(), TrendLogError> {
        record.validate()?;
        self.check_generation(record.generation)?;
        if self.phase != TrendLogPhase::Running {
            return Err(TrendLogError::WrongPhase);
        }
        if self.accepted_record_digests.contains(&record.digest)
            || self.pending_record_digests.contains_key(&record.digest)
        {
            return Err(TrendLogError::DuplicateRecord);
        }
        if !self.pending_record_digests.is_empty() {
            return Err(TrendLogError::InvalidRecord);
        }
        if self.pending_record_digests.len() >= MAX_TREND_LOG_RECORD_DIGESTS {
            return Err(TrendLogError::DigestCapacity);
        }
        if let (Some(last), Some(next)) = (self.last_committed_sequence, record.sequence_number) {
            if next != next_sequence(last) {
                return Err(TrendLogError::InvalidRecord);
            }
        }
        self.pending_record_digests
            .insert(record.digest.clone(), record.sequence_number);
        Ok(())
    }

    /// Call only after durable archive append succeeds. A failed append leaves
    /// the digest pending; the caller can explicitly release it for retry.
    pub fn confirm_record_committed(
        &mut self,
        generation: u64,
        digest: &str,
        sequence: Option<u64>,
    ) -> Result<(), TrendLogError> {
        self.check_generation(generation)?;
        if self.phase != TrendLogPhase::Running {
            return Err(TrendLogError::WrongPhase);
        }
        let admitted_sequence = self
            .pending_record_digests
            .get(digest)
            .copied()
            .ok_or(TrendLogError::DuplicateRecord)?;
        if admitted_sequence != sequence {
            return Err(TrendLogError::InvalidRecord);
        }
        if let Some(value) = sequence {
            if let Some(last) = self.last_committed_sequence {
                if value != next_sequence(last) {
                    return Err(TrendLogError::InvalidRecord);
                }
            }
        }
        self.pending_record_digests.remove(digest);
        if self.accepted_record_digests.len() >= MAX_TREND_LOG_RECORD_DIGESTS {
            if let Some(oldest) = self.accepted_digest_order.pop_front() {
                self.accepted_record_digests.remove(&oldest);
            }
        }
        self.accepted_record_digests.insert(digest.to_owned());
        self.accepted_digest_order.push_back(digest.to_owned());
        if let Some(value) = sequence {
            self.last_committed_sequence = Some(value);
        }
        Ok(())
    }

    pub fn release_uncommitted_record(
        &mut self,
        generation: u64,
        digest: &str,
    ) -> Result<(), TrendLogError> {
        self.check_generation(generation)?;
        if self.phase != TrendLogPhase::Running {
            return Err(TrendLogError::WrongPhase);
        }
        if self.pending_record_digests.remove(digest).is_none() {
            return Err(TrendLogError::DuplicateRecord);
        }
        Ok(())
    }

    /// Stop invalidates the generation before cancelling COV/poll tasks. Late
    /// worker replies from the previous generation are rejected by every API.
    /// Rebind a stopped/failed remote extension to a newly authenticated
    /// Station generation after Supervisor recovery. Running subscriptions
    /// cannot be transferred across generations.
    pub fn rebind_generation(
        &mut self,
        expected_revision: u64,
        next_generation: u64,
    ) -> Result<u64, TrendLogError> {
        self.check_revision(expected_revision)?;
        if !matches!(self.phase, TrendLogPhase::Stopped | TrendLogPhase::Failed)
            || next_generation <= self.generation
        {
            return Err(TrendLogError::WrongPhase);
        }
        let next_revision = self
            .lifecycle_revision
            .checked_add(1)
            .ok_or(TrendLogError::CounterOverflow)?;
        self.generation = next_generation;
        self.config.station_generation = next_generation;
        self.phase = TrendLogPhase::Stopped;
        self.acquisition = None;
        self.subscription = None;
        self.last_poll_due_at_ms = None;
        self.pending_record_digests.clear();
        self.failure = None;
        self.lifecycle_revision = next_revision;
        Ok(self.lifecycle_revision)
    }

    pub fn stop(&mut self, expected_revision: u64) -> Result<u64, TrendLogError> {
        self.check_revision(expected_revision)?;
        if self.phase == TrendLogPhase::Stopped {
            return Ok(self.lifecycle_revision);
        }
        let next_generation = self
            .generation
            .checked_add(1)
            .ok_or(TrendLogError::CounterOverflow)?;
        self.bump_revision()?;
        self.phase = TrendLogPhase::Stopping;
        self.pending_record_digests.clear();
        self.subscription = None;
        self.last_poll_due_at_ms = None;
        self.acquisition = None;
        self.generation = next_generation;
        self.phase = TrendLogPhase::Stopped;
        Ok(self.lifecycle_revision)
    }

    pub fn fail(
        &mut self,
        generation: u64,
        reason: impl Into<String>,
    ) -> Result<(), TrendLogError> {
        self.check_generation(generation)?;
        if self.phase == TrendLogPhase::Stopped {
            return Err(TrendLogError::WrongPhase);
        }
        self.phase = TrendLogPhase::Failed;
        self.pending_record_digests.clear();
        self.acquisition = None;
        self.subscription = None;
        self.last_poll_due_at_ms = None;
        let reason = reason.into();
        self.failure = Some(reason.chars().take(256).collect());
        Ok(())
    }

    pub fn validate(&self) -> Result<(), TrendLogError> {
        self.config.validate()?;
        if self.generation == 0
            || self.lifecycle_revision == 0
            || self.accepted_record_digests.len() > MAX_TREND_LOG_RECORD_DIGESTS
            || self.pending_record_digests.len() > MAX_TREND_LOG_RECORD_DIGESTS
            || self.accepted_digest_order.len() != self.accepted_record_digests.len()
            || self
                .accepted_digest_order
                .iter()
                .collect::<BTreeSet<_>>()
                .len()
                != self.accepted_digest_order.len()
            || self
                .accepted_digest_order
                .iter()
                .any(|digest| !self.accepted_record_digests.contains(digest))
            || self
                .accepted_record_digests
                .iter()
                .any(|v| v.is_empty() || v.len() > 256)
            || self.pending_record_digests.iter().any(|(v, sequence)| {
                v.is_empty()
                    || v.len() > 256
                    || sequence.is_some_and(|n| n == 0 || n > u32::MAX as u64)
            })
        {
            return Err(TrendLogError::InvalidConfig);
        }
        if let Some(sub) = &self.subscription {
            if sub.lifetime_seconds == 0
                || sub.lifetime_seconds > 86_400
                || sub.renewal_due_at_ms > sub.expires_at_ms
                || self.acquisition != Some(TrendLogAcquisition::Cov)
                || !matches!(self.phase, TrendLogPhase::Starting | TrendLogPhase::Running)
            {
                return Err(TrendLogError::InvalidSubscription);
            }
        }
        if self.phase == TrendLogPhase::Running {
            match self.acquisition {
                Some(TrendLogAcquisition::Cov) if self.subscription.is_none() => {
                    return Err(TrendLogError::InvalidSubscription)
                }
                Some(TrendLogAcquisition::Polling) if self.last_poll_due_at_ms.is_none() => {
                    return Err(TrendLogError::InvalidConfig)
                }
                None => return Err(TrendLogError::InvalidConfig),
                _ => {}
            }
        }
        if matches!(self.phase, TrendLogPhase::Stopped | TrendLogPhase::Failed)
            && (self.subscription.is_some()
                || self.last_poll_due_at_ms.is_some()
                || self.acquisition.is_some())
        {
            return Err(TrendLogError::InvalidConfig);
        }
        if self
            .last_committed_sequence
            .is_some_and(|v| v == 0 || v > u32::MAX as u64)
        {
            return Err(TrendLogError::InvalidRecord);
        }
        Ok(())
    }

    fn check_generation(&self, generation: u64) -> Result<(), TrendLogError> {
        if generation == 0 || generation != self.generation {
            Err(TrendLogError::StaleGeneration)
        } else {
            Ok(())
        }
    }
    fn check_revision(&self, revision: u64) -> Result<(), TrendLogError> {
        if revision != self.lifecycle_revision {
            Err(TrendLogError::StaleRevision)
        } else {
            Ok(())
        }
    }
    fn bump_revision(&mut self) -> Result<(), TrendLogError> {
        self.lifecycle_revision = self
            .lifecycle_revision
            .checked_add(1)
            .ok_or(TrendLogError::CounterOverflow)?;
        Ok(())
    }
}

pub fn next_sequence(sequence: u64) -> u64 {
    if sequence >= u32::MAX as u64 {
        1
    } else {
        sequence + 1
    }
}

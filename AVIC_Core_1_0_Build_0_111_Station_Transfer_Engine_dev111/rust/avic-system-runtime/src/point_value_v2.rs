//! Additive PointValue v2 schema foundation.
//!
//! This module defines typed v2 envelopes only. It does not replace PointValue
//! v1, execute Point Class policies, calculate freshness, persist values, or
//! publish production quality transitions. WorkerSampleV2 contains source
//! observations only; CanonicalPointValueV2 is owned by Station Runtime.

use serde_json::Value;

pub const POINT_VALUE_V2_SCHEMA_VERSION: u16 = 2;
pub const MAX_POINT_ID_BYTES: usize = 128;
pub const MAX_SOURCE_ID_BYTES: usize = 128;
pub const MAX_POINT_CLASS_ID_BYTES: usize = 128;
pub const MAX_STATUS_NAMESPACE_BYTES: usize = 64;
pub const MAX_STATUS_CODE_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceQuality {
    Good,
    Uncertain,
    Bad,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectiveQuality {
    Good,
    Uncertain,
    Bad,
    CommLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceTimestampQuality {
    Valid,
    Missing,
    Invalid,
    Untrusted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceTimestampBasis {
    UtcUnixEpochNanoseconds,
    Unknown,
    NotProvided,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreshnessState {
    NotApplicable,
    Fresh,
    AtRisk,
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreshnessBasis {
    None,
    SourceTimestamp,
    ReceiveTime,
    SubscriptionLease,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityReason {
    None,
    SourceUncertain,
    SourceBad,
    SourceStatusUnknown,
    SourceMappingUnavailable,
    SourceCommunicationLost,
    FreshnessExpired,
    FreshnessAtRisk,
    PointSequenceGap,
    SubscriptionLeaseExpired,
    SourceTimestampInvalid,
    SourceTimestampTooOld,
    SourceTimestampInFuture,
    PointBindingInvalid,
    GenerationFenced,
    SampleSequenceInvalid,
    RuntimeRecovering,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceStatus {
    pub namespace: String,
    pub code: String,
}

/// Source-observed sample received from one authenticated Worker session.
/// This type intentionally has no EffectiveQuality, Point Class, or deadline.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkerSampleV2 {
    pub point_id: String,
    pub value: Value,
    pub source_quality: SourceQuality,
    pub source_status: Option<SourceStatus>,
    pub source_timestamp_ns: Option<u64>,
    pub source_timestamp_basis: SourceTimestampBasis,
    pub source_timestamp_precision_ns: Option<u64>,
    pub source_timestamp_quality: SourceTimestampQuality,
    pub native_source_sequence: Option<u64>,
    pub source_id: String,
    pub generation: u64,
    pub point_sequence: u64,
    pub schema_version: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerSampleV2Error {
    UnsupportedSchemaVersion(u16),
    InvalidPointId,
    InvalidSourceId,
    InvalidGeneration,
    InvalidPointSequence,
    InvalidSourceStatus,
    TimestampQualityMismatch,
}

/// Runtime-owned canonical value. Point Class identity is resolved from the
/// active trusted Station Manifest; it is never accepted from Worker payload.
#[derive(Clone, Debug, PartialEq)]
pub struct CanonicalPointValueV2 {
    pub point_id: String,
    pub value: Value,
    pub source_quality: SourceQuality,
    pub effective_quality: EffectiveQuality,
    pub source_status: Option<SourceStatus>,
    pub source_timestamp_ns: Option<u64>,
    pub source_timestamp_basis: SourceTimestampBasis,
    pub source_timestamp_precision_ns: Option<u64>,
    pub source_timestamp_quality: SourceTimestampQuality,
    pub native_source_sequence: Option<u64>,
    pub receive_timestamp_ns: u64,
    pub server_timestamp_ns: u64,
    pub last_valid_receive_timestamp_ns: Option<u64>,
    pub freshness_state: FreshnessState,
    pub freshness_basis: FreshnessBasis,
    /// Snapshot age computed from Station Runtime's monotonic clock.
    /// This is a duration, not a portable monotonic clock reading.
    pub age_at_snapshot_ns: Option<u64>,
    pub quality_reason: QualityReason,
    pub source_id: String,
    pub generation: u64,
    pub point_sequence: u64,
    pub point_class_id: String,
    pub point_class_version: String,
    /// Fixed-width diagnostic bitset; no unbounded reason/event list.
    pub diagnostic_flags: u64,
    pub schema_version: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CanonicalPointValueV2Error {
    UnsupportedSchemaVersion(u16),
    InvalidPointId,
    InvalidSourceId,
    InvalidGeneration,
    InvalidPointSequence,
    InvalidPointClassId,
    InvalidPointClassVersion,
    InvalidSourceStatus,
    TimestampQualityMismatch,
    FreshnessBasisMismatch,
    InvalidEffectiveQualityCombination,
    InvalidTimestampOrder,
}

fn valid_identifier(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

fn valid_status(status: &SourceStatus) -> bool {
    valid_identifier(&status.namespace, MAX_STATUS_NAMESPACE_BYTES)
        && valid_identifier(&status.code, MAX_STATUS_CODE_BYTES)
}

fn timestamp_metadata_matches(
    timestamp: Option<u64>,
    basis: SourceTimestampBasis,
    precision_ns: Option<u64>,
    quality: SourceTimestampQuality,
) -> bool {
    match (timestamp, basis, precision_ns, quality) {
        (
            Some(_),
            SourceTimestampBasis::UtcUnixEpochNanoseconds,
            Some(precision),
            SourceTimestampQuality::Valid,
        ) if precision > 0 => true,
        (
            Some(_),
            SourceTimestampBasis::Unknown | SourceTimestampBasis::UtcUnixEpochNanoseconds,
            precision,
            SourceTimestampQuality::Invalid | SourceTimestampQuality::Untrusted,
        ) => precision.is_none_or(|value| value > 0),
        (
            None,
            SourceTimestampBasis::Unknown,
            None,
            SourceTimestampQuality::Invalid | SourceTimestampQuality::Untrusted,
        ) => true,
        (None, SourceTimestampBasis::NotProvided, None, SourceTimestampQuality::Missing) => true,
        _ => false,
    }
}

impl WorkerSampleV2 {
    pub fn validate(&self) -> Result<(), WorkerSampleV2Error> {
        if self.schema_version != POINT_VALUE_V2_SCHEMA_VERSION {
            return Err(WorkerSampleV2Error::UnsupportedSchemaVersion(
                self.schema_version,
            ));
        }
        if !valid_identifier(&self.point_id, MAX_POINT_ID_BYTES) {
            return Err(WorkerSampleV2Error::InvalidPointId);
        }
        if !valid_identifier(&self.source_id, MAX_SOURCE_ID_BYTES) {
            return Err(WorkerSampleV2Error::InvalidSourceId);
        }
        if self.generation == 0 {
            return Err(WorkerSampleV2Error::InvalidGeneration);
        }
        if self.point_sequence == 0 {
            return Err(WorkerSampleV2Error::InvalidPointSequence);
        }
        if self
            .source_status
            .as_ref()
            .is_some_and(|status| !valid_status(status))
        {
            return Err(WorkerSampleV2Error::InvalidSourceStatus);
        }
        if !timestamp_metadata_matches(
            self.source_timestamp_ns,
            self.source_timestamp_basis,
            self.source_timestamp_precision_ns,
            self.source_timestamp_quality,
        ) {
            return Err(WorkerSampleV2Error::TimestampQualityMismatch);
        }
        Ok(())
    }
}

impl CanonicalPointValueV2 {
    pub fn validate(&self) -> Result<(), CanonicalPointValueV2Error> {
        if self.schema_version != POINT_VALUE_V2_SCHEMA_VERSION {
            return Err(CanonicalPointValueV2Error::UnsupportedSchemaVersion(
                self.schema_version,
            ));
        }
        if !valid_identifier(&self.point_id, MAX_POINT_ID_BYTES) {
            return Err(CanonicalPointValueV2Error::InvalidPointId);
        }
        if !valid_identifier(&self.source_id, MAX_SOURCE_ID_BYTES) {
            return Err(CanonicalPointValueV2Error::InvalidSourceId);
        }
        if self.generation == 0 {
            return Err(CanonicalPointValueV2Error::InvalidGeneration);
        }
        if self.point_sequence == 0 {
            return Err(CanonicalPointValueV2Error::InvalidPointSequence);
        }
        if !valid_identifier(&self.point_class_id, MAX_POINT_CLASS_ID_BYTES) {
            return Err(CanonicalPointValueV2Error::InvalidPointClassId);
        }
        if !valid_identifier(&self.point_class_version, 64) {
            return Err(CanonicalPointValueV2Error::InvalidPointClassVersion);
        }
        if self
            .source_status
            .as_ref()
            .is_some_and(|status| !valid_status(status))
        {
            return Err(CanonicalPointValueV2Error::InvalidSourceStatus);
        }
        if !timestamp_metadata_matches(
            self.source_timestamp_ns,
            self.source_timestamp_basis,
            self.source_timestamp_precision_ns,
            self.source_timestamp_quality,
        ) {
            return Err(CanonicalPointValueV2Error::TimestampQualityMismatch);
        }
        if (self.freshness_state == FreshnessState::NotApplicable)
            != (self.freshness_basis == FreshnessBasis::None)
        {
            return Err(CanonicalPointValueV2Error::FreshnessBasisMismatch);
        }
        if self
            .source_timestamp_ns
            .is_some_and(|source| source > self.server_timestamp_ns)
            && self.source_timestamp_quality == SourceTimestampQuality::Valid
        {
            return Err(CanonicalPointValueV2Error::InvalidTimestampOrder);
        }
        if self.effective_quality == EffectiveQuality::Good
            && (self.source_quality != SourceQuality::Good
                || self.freshness_state == FreshnessState::Expired
                || self.source_timestamp_quality == SourceTimestampQuality::Invalid
                || self.source_timestamp_quality == SourceTimestampQuality::Untrusted
                || self.quality_reason != QualityReason::None)
        {
            return Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination);
        }
        if self.source_quality == SourceQuality::Bad
            && matches!(
                self.effective_quality,
                EffectiveQuality::Good | EffectiveQuality::Uncertain
            )
        {
            return Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination);
        }
        if matches!(
            self.effective_quality,
            EffectiveQuality::Uncertain | EffectiveQuality::Bad
        ) && self.quality_reason == QualityReason::None
        {
            return Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination);
        }
        if self.effective_quality == EffectiveQuality::CommLost
            && !matches!(
                self.quality_reason,
                QualityReason::SourceCommunicationLost
                    | QualityReason::FreshnessExpired
                    | QualityReason::SubscriptionLeaseExpired
            )
        {
            return Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination);
        }
        if matches!(
            self.quality_reason,
            QualityReason::FreshnessExpired | QualityReason::SubscriptionLeaseExpired
        ) && (self.effective_quality != EffectiveQuality::CommLost
            || self.freshness_state != FreshnessState::Expired)
        {
            return Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination);
        }
        if self.quality_reason == QualityReason::SubscriptionLeaseExpired
            && self.freshness_basis != FreshnessBasis::SubscriptionLease
        {
            return Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination);
        }
        if self.quality_reason == QualityReason::SourceCommunicationLost
            && self.effective_quality != EffectiveQuality::CommLost
        {
            return Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination);
        }
        if self.source_quality == SourceQuality::Unknown
            && self.effective_quality == EffectiveQuality::Good
        {
            return Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> WorkerSampleV2 {
        WorkerSampleV2 {
            point_id: "ahu.supply.temp".to_owned(),
            value: Value::from(21.5),
            source_quality: SourceQuality::Good,
            source_status: None,
            source_timestamp_ns: Some(100),
            source_timestamp_basis: SourceTimestampBasis::UtcUnixEpochNanoseconds,
            source_timestamp_precision_ns: Some(1_000_000),
            source_timestamp_quality: SourceTimestampQuality::Valid,
            native_source_sequence: Some(9001),
            source_id: "worker:ahu-01".to_owned(),
            generation: 7,
            point_sequence: 42,
            schema_version: POINT_VALUE_V2_SCHEMA_VERSION,
        }
    }

    fn canonical() -> CanonicalPointValueV2 {
        CanonicalPointValueV2 {
            point_id: "ahu.supply.temp".to_owned(),
            value: Value::from(21.5),
            source_quality: SourceQuality::Good,
            effective_quality: EffectiveQuality::Good,
            source_status: None,
            source_timestamp_ns: Some(100),
            source_timestamp_basis: SourceTimestampBasis::UtcUnixEpochNanoseconds,
            source_timestamp_precision_ns: Some(1_000_000),
            source_timestamp_quality: SourceTimestampQuality::Valid,
            native_source_sequence: Some(9001),
            receive_timestamp_ns: 110,
            server_timestamp_ns: 111,
            last_valid_receive_timestamp_ns: Some(110),
            freshness_state: FreshnessState::Fresh,
            freshness_basis: FreshnessBasis::ReceiveTime,
            age_at_snapshot_ns: Some(1),
            quality_reason: QualityReason::None,
            source_id: "worker:ahu-01".to_owned(),
            generation: 7,
            point_sequence: 42,
            point_class_id: "avic:periodic-analog".to_owned(),
            point_class_version: "1.0.0".to_owned(),
            diagnostic_flags: 0,
            schema_version: POINT_VALUE_V2_SCHEMA_VERSION,
        }
    }

    #[test]
    fn worker_sample_has_no_runtime_effective_quality_or_point_class_fields() {
        let value = sample();
        assert_eq!(value.validate(), Ok(()));
        // Compile-time shape intentionally exposes only source-observed fields.
        assert_eq!(value.source_quality, SourceQuality::Good);
    }

    #[test]
    fn worker_sample_rejects_invalid_point_identity() {
        let mut value = sample();
        value.point_id = " ".to_owned();
        assert_eq!(value.validate(), Err(WorkerSampleV2Error::InvalidPointId));
    }

    #[test]
    fn native_source_sequence_zero_is_valid_protocol_value() {
        let mut sample = sample();
        sample.native_source_sequence = Some(0);
        assert_eq!(sample.validate(), Ok(()));
        let mut canonical = canonical();
        canonical.native_source_sequence = Some(0);
        assert_eq!(canonical.validate(), Ok(()));
    }

    #[test]
    fn worker_sample_rejects_invalid_generation_sequence_and_schema() {
        let mut value = sample();
        value.generation = 0;
        assert_eq!(
            value.validate(),
            Err(WorkerSampleV2Error::InvalidGeneration)
        );
        value.generation = 7;
        value.point_sequence = 0;
        assert_eq!(
            value.validate(),
            Err(WorkerSampleV2Error::InvalidPointSequence)
        );
        value.point_sequence = 42;
        value.schema_version = 1;
        assert_eq!(
            value.validate(),
            Err(WorkerSampleV2Error::UnsupportedSchemaVersion(1))
        );
    }

    #[test]
    fn worker_sample_rejects_missing_timestamp_with_valid_quality() {
        let mut value = sample();
        value.source_timestamp_ns = None;
        assert_eq!(
            value.validate(),
            Err(WorkerSampleV2Error::TimestampQualityMismatch)
        );
        value.source_timestamp_basis = SourceTimestampBasis::NotProvided;
        value.source_timestamp_precision_ns = None;
        value.source_timestamp_quality = SourceTimestampQuality::Missing;
        assert_eq!(value.validate(), Ok(()));
        value.source_timestamp_basis = SourceTimestampBasis::Unknown;
        value.source_timestamp_quality = SourceTimestampQuality::Invalid;
        assert_eq!(value.validate(), Ok(()));
    }

    #[test]
    fn worker_sample_rejects_unbounded_or_invalid_status_identity() {
        let mut value = sample();
        value.source_status = Some(SourceStatus {
            namespace: "protocol:bacnet".to_owned(),
            code: "  ".to_owned(),
        });
        assert_eq!(
            value.validate(),
            Err(WorkerSampleV2Error::InvalidSourceStatus)
        );
    }

    #[test]
    fn canonical_rejects_invalid_point_identity() {
        let mut value = canonical();
        value.point_id = " ".to_owned();
        assert_eq!(
            value.validate(),
            Err(CanonicalPointValueV2Error::InvalidPointId)
        );
    }

    #[test]
    fn canonical_good_requires_good_source_and_valid_freshness_evidence() {
        let mut value = canonical();
        assert_eq!(value.validate(), Ok(()));
        value.source_quality = SourceQuality::Unknown;
        assert_eq!(
            value.validate(),
            Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination)
        );
    }

    #[test]
    fn canonical_comm_lost_requires_explicit_runtime_reason() {
        let mut value = canonical();
        value.effective_quality = EffectiveQuality::CommLost;
        value.quality_reason = QualityReason::FreshnessExpired;
        assert_eq!(
            value.validate(),
            Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination)
        );
        value.freshness_state = FreshnessState::Expired;
        assert_eq!(value.validate(), Ok(()));
        value.freshness_state = FreshnessState::Fresh;
        value.quality_reason = QualityReason::SourceBad;
        assert_eq!(
            value.validate(),
            Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination)
        );
    }

    #[test]
    fn canonical_freshness_state_and_basis_must_match() {
        let mut value = canonical();
        value.freshness_state = FreshnessState::NotApplicable;
        assert_eq!(
            value.validate(),
            Err(CanonicalPointValueV2Error::FreshnessBasisMismatch)
        );
    }

    #[test]
    fn canonical_rejects_source_timestamp_in_future_when_claimed_valid() {
        let mut value = canonical();
        value.source_timestamp_ns = Some(999);
        assert_eq!(
            value.validate(),
            Err(CanonicalPointValueV2Error::InvalidTimestampOrder)
        );
    }

    #[test]
    fn unknown_source_quality_can_never_be_effective_good() {
        let mut value = canonical();
        value.source_quality = SourceQuality::Unknown;
        value.effective_quality = EffectiveQuality::Good;
        value.quality_reason = QualityReason::None;
        assert_eq!(
            value.validate(),
            Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination)
        );
    }

    #[test]
    fn invalid_source_timestamp_cannot_be_effective_good_but_is_preserved() {
        let mut value = canonical();
        value.source_timestamp_quality = SourceTimestampQuality::Untrusted;
        assert_eq!(
            value.validate(),
            Err(CanonicalPointValueV2Error::InvalidEffectiveQualityCombination)
        );
        value.effective_quality = EffectiveQuality::Uncertain;
        value.quality_reason = QualityReason::SourceTimestampInvalid;
        assert_eq!(value.validate(), Ok(()));
        value.source_timestamp_ns = None;
        value.source_timestamp_basis = SourceTimestampBasis::Unknown;
        value.source_timestamp_precision_ns = None;
        value.source_timestamp_quality = SourceTimestampQuality::Invalid;
        assert_eq!(value.validate(), Ok(()));
    }
}

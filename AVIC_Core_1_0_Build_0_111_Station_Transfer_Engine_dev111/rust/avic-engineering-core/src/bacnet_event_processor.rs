//! Niagara BBacnetEventProcessor / BBacnetAlarmDeviceExt semantics.
//!
//! Station owns alarm identity, deduplication, state and acknowledgement
//! intent. The Worker owns confirmed/unconfirmed EventNotification and
//! AcknowledgeAlarm APDU transport. Device addresses are resolved at dispatch
//! time from the current trusted device registry; they are never persisted as
//! the authoritative destination.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const BACNET_EVENT_PROCESSOR_MAX_ALARMS: usize = 32_768;
pub const BACNET_EVENT_PROCESSOR_MAX_EVENT_DIGESTS: usize = 65_536;
pub const BACNET_EVENT_PROCESSOR_MAX_TEXT_BYTES: usize = 1_024;
pub const BACNET_MAX_EVENT_INSTANCE: u32 = 4_194_302;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlarmEventState {
    Normal,
    Offnormal,
    Fault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlarmNotifyType {
    Alarm,
    Event,
    AckNotification,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlarmCorrelationKey {
    pub initiating_device_instance: u32,
    pub event_object_type: u16,
    pub event_object_instance: u32,
    pub process_identifier: u32,
    /// Stable Niagara alarm UUID/facet identity, when supplied.
    pub alarm_uuid: Option<String>,
}

impl AlarmCorrelationKey {
    pub fn validate(&self) -> Result<(), EventProcessorError> {
        if self.initiating_device_instance > BACNET_MAX_EVENT_INSTANCE
            || self.event_object_type > 1_023
            || self.event_object_instance > BACNET_MAX_EVENT_INSTANCE
            || self
                .alarm_uuid
                .as_ref()
                .is_some_and(|v| v.trim().is_empty() || v.len() > 128)
        {
            return Err(EventProcessorError::InvalidIdentity);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlarmEventTimestamp {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub hundredth: u8,
}

impl AlarmEventTimestamp {
    pub fn validate(&self) -> Result<(), EventProcessorError> {
        let leap = self.year % 400 == 0 || (self.year % 4 == 0 && self.year % 100 != 0);
        let days = match self.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => 0,
        };
        if self.year > 9_999
            || self.day == 0
            || self.day > days
            || (self.weekday != 255 && !(1..=7).contains(&self.weekday))
            || self.hour > 23
            || self.minute > 59
            || self.second > 59
            || self.hundredth > 99
        {
            return Err(EventProcessorError::InvalidTimestamp);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlarmEventNotification {
    pub key: AlarmCorrelationKey,
    pub timestamp: AlarmEventTimestamp,
    pub notify_type: AlarmNotifyType,
    pub from_state: AlarmEventState,
    pub to_state: AlarmEventState,
    pub notification_class: u32,
    pub priority: u8,
    pub ack_required: bool,
    pub confirmed: bool,
    pub message_text: Option<String>,
    /// Worker digest of the exact decoded EventNotification payload.
    pub payload_digest: String,
}

impl AlarmEventNotification {
    pub fn validate(&self) -> Result<(), EventProcessorError> {
        self.key.validate()?;
        self.timestamp.validate()?;
        if !(1..=16).contains(&self.priority)
            || self.notification_class > BACNET_MAX_EVENT_INSTANCE
            || self
                .message_text
                .as_ref()
                .is_some_and(|v| v.len() > BACNET_EVENT_PROCESSOR_MAX_TEXT_BYTES)
            || self.payload_digest.is_empty()
            || self.payload_digest.len() > 256
        {
            return Err(EventProcessorError::InvalidNotification);
        }
        if self.from_state == self.to_state {
            return Err(EventProcessorError::InvalidTransition);
        }
        if self.notify_type == AlarmNotifyType::AckNotification && self.ack_required {
            return Err(EventProcessorError::InvalidNotification);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlarmAcknowledgementState {
    NotRequired,
    Required,
    DispatchPending,
    Acknowledged,
    DispatchFailed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationAlarmRecord {
    pub key: AlarmCorrelationKey,
    pub first_seen: AlarmEventTimestamp,
    pub last_seen: AlarmEventTimestamp,
    pub current_state: AlarmEventState,
    pub notification_class: u32,
    pub priority: u8,
    pub message_text: Option<String>,
    pub acknowledgement: AlarmAcknowledgementState,
    pub last_payload_digest: String,
    pub revision: u64,
}

/// Trusted Station-side metadata needed to turn one OWS summary into the
/// canonical Niagara alarm identity. None of these values are accepted from
/// the remote summary as an authority for Station routing or correlation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsEventBinding {
    pub process_identifier: u32,
    pub alarm_uuid: Option<String>,
    pub notification_class: u32,
    pub priority_override: Option<u8>,
    pub message_text: Option<String>,
    pub timestamp: AlarmEventTimestamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventProcessorError {
    InvalidIdentity,
    InvalidTimestamp,
    InvalidNotification,
    InvalidTransition,
    UnknownAlarm,
    AcknowledgementNotRequired,
    AcknowledgementAlreadyPending,
    AcknowledgementAlreadyCompleted,
    AlarmNotResolved,
    InvalidDeviceAddress,
    CapacityExceeded,
    RevisionOverflow,
    StaleRevision,
    MissingOwsBinding,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventProcessor {
    alarms: BTreeMap<AlarmCorrelationKey, StationAlarmRecord>,
    #[serde(default)]
    seen_payload_digests: BTreeSet<String>,
    #[serde(default)]
    digest_order: VecDeque<String>,
}

impl BacnetEventProcessor {
    /// Ingest an already decoded EventNotification. Duplicate payloads are
    /// idempotent; a new state transition is accepted only when its fromState
    /// matches the Station's current state. The correlation key includes all
    /// Niagara identity facets, not merely the event object identifier.
    pub fn ingest(
        &mut self,
        notification: AlarmEventNotification,
    ) -> Result<bool, EventProcessorError> {
        notification.validate()?;
        let payload_digest = notification.payload_digest.clone();
        if self.seen_payload_digests.contains(&payload_digest) {
            return Ok(false);
        }
        if let Some(existing) = self.alarms.get_mut(&notification.key) {
            if existing.last_payload_digest == notification.payload_digest {
                return Ok(false);
            }
            if existing.current_state != notification.from_state {
                return Err(EventProcessorError::InvalidTransition);
            }
            let next_revision = existing
                .revision
                .checked_add(1)
                .ok_or(EventProcessorError::RevisionOverflow)?;
            existing.current_state = notification.to_state;
            existing.last_seen = notification.timestamp;
            existing.notification_class = notification.notification_class;
            existing.priority = notification.priority;
            existing.message_text = notification.message_text;
            existing.last_payload_digest = payload_digest.clone();
            existing.acknowledgement = if notification.ack_required {
                AlarmAcknowledgementState::Required
            } else {
                AlarmAcknowledgementState::NotRequired
            };
            existing.revision = next_revision;
            self.remember_payload_digest(&payload_digest);
            return Ok(true);
        }
        if self.alarms.len() >= BACNET_EVENT_PROCESSOR_MAX_ALARMS {
            return Err(EventProcessorError::CapacityExceeded);
        }
        self.alarms.insert(
            notification.key.clone(),
            StationAlarmRecord {
                key: notification.key,
                first_seen: notification.timestamp.clone(),
                last_seen: notification.timestamp,
                current_state: notification.to_state,
                notification_class: notification.notification_class,
                priority: notification.priority,
                message_text: notification.message_text,
                acknowledgement: if notification.ack_required {
                    AlarmAcknowledgementState::Required
                } else {
                    AlarmAcknowledgementState::NotRequired
                },
                last_payload_digest: payload_digest.clone(),
                revision: 1,
            },
        );
        self.remember_payload_digest(&payload_digest);
        Ok(true)
    }

    /// Feed Niagara OWS GetEventInformation/GetAlarmSummary snapshots into
    /// the Station alarm model. Process ID, UUID and notification class are
    /// supplied from the Station's EventEnrollment/facet registry; no values
    /// are guessed from the remote event summary.
    pub fn ingest_ows_summary(
        &mut self,
        initiating_device_instance: u32,
        process_identifier: u32,
        alarm_uuid: Option<String>,
        notification_class: u32,
        priority_override: Option<u8>,
        message_text: Option<String>,
        timestamp: AlarmEventTimestamp,
        summary: &crate::bacnet_ows::BacnetOwsEventSummary,
    ) -> Result<bool, EventProcessorError> {
        summary
            .validate()
            .map_err(|_| EventProcessorError::InvalidNotification)?;
        timestamp.validate()?;
        if initiating_device_instance > BACNET_MAX_EVENT_INSTANCE
            || notification_class > BACNET_MAX_EVENT_INSTANCE
            || message_text
                .as_ref()
                .is_some_and(|value| value.len() > BACNET_EVENT_PROCESSOR_MAX_TEXT_BYTES)
        {
            return Err(EventProcessorError::InvalidNotification);
        }
        let current_state = match summary.event_state {
            crate::bacnet_ows::BacnetOwsEventStateFilter::Normal => AlarmEventState::Normal,
            crate::bacnet_ows::BacnetOwsEventStateFilter::Fault => AlarmEventState::Fault,
            crate::bacnet_ows::BacnetOwsEventStateFilter::Offnormal
            | crate::bacnet_ows::BacnetOwsEventStateFilter::HighLimit
            | crate::bacnet_ows::BacnetOwsEventStateFilter::LowLimit
            | crate::bacnet_ows::BacnetOwsEventStateFilter::LifeSafetyAlarm => {
                AlarmEventState::Offnormal
            }
            crate::bacnet_ows::BacnetOwsEventStateFilter::All
            | crate::bacnet_ows::BacnetOwsEventStateFilter::Other(_) => {
                return Err(EventProcessorError::InvalidNotification)
            }
        };
        let priority = summary
            .priority_for_current_state()
            .or(priority_override)
            .ok_or(EventProcessorError::InvalidNotification)?;
        if !(1..=16).contains(&priority) {
            return Err(EventProcessorError::InvalidNotification);
        }
        let key = AlarmCorrelationKey {
            initiating_device_instance,
            event_object_type: summary.object_type,
            event_object_instance: summary.object_instance,
            process_identifier,
            alarm_uuid,
        };
        key.validate()?;
        let ack_state = if summary.is_acknowledged() {
            AlarmAcknowledgementState::Acknowledged
        } else {
            AlarmAcknowledgementState::Required
        };
        let canonical = serde_json::to_vec(&(
            &key,
            summary,
            notification_class,
            priority,
            &message_text,
            &timestamp,
        ))
        .map_err(|_| EventProcessorError::InvalidNotification)?;
        let digest = stable_event_fingerprint(&canonical);
        if self.seen_payload_digests.contains(&digest) {
            return Ok(false);
        }

        if let Some(existing) = self.alarms.get_mut(&key) {
            let next_revision = existing
                .revision
                .checked_add(1)
                .ok_or(EventProcessorError::RevisionOverflow)?;
            existing.current_state = current_state;
            existing.last_seen = timestamp;
            existing.notification_class = notification_class;
            existing.priority = priority;
            existing.message_text = message_text;
            existing.acknowledgement = ack_state;
            existing.last_payload_digest = digest.clone();
            existing.revision = next_revision;
        } else {
            if self.alarms.len() >= BACNET_EVENT_PROCESSOR_MAX_ALARMS {
                return Err(EventProcessorError::CapacityExceeded);
            }
            self.alarms.insert(
                key.clone(),
                StationAlarmRecord {
                    key,
                    first_seen: timestamp.clone(),
                    last_seen: timestamp,
                    current_state,
                    notification_class,
                    priority,
                    message_text,
                    acknowledgement: ack_state,
                    last_payload_digest: digest.clone(),
                    revision: 1,
                },
            );
        }
        self.remember_payload_digest(&digest);
        Ok(true)
    }

    /// Import one Niagara OWS GetEventInformation/GetAlarmSummary page as
    /// an atomic Station update. Every summary must have a trusted enrollment
    /// binding; a missing binding or invalid item leaves the processor unchanged.
    pub fn ingest_ows_page_atomic(
        &mut self,
        initiating_device_instance: u32,
        bindings: &BTreeMap<(u16, u32), BacnetOwsEventBinding>,
        summaries: &[crate::bacnet_ows::BacnetOwsEventSummary],
    ) -> Result<usize, EventProcessorError> {
        if initiating_device_instance > BACNET_MAX_EVENT_INSTANCE
            || summaries.is_empty()
            || summaries.len() > 256
        {
            return Err(EventProcessorError::InvalidNotification);
        }
        let mut identities = BTreeSet::new();
        for summary in summaries {
            summary
                .validate()
                .map_err(|_| EventProcessorError::InvalidNotification)?;
            if !identities.insert((summary.object_type, summary.object_instance)) {
                return Err(EventProcessorError::InvalidIdentity);
            }
            if !bindings.contains_key(&(summary.object_type, summary.object_instance)) {
                return Err(EventProcessorError::MissingOwsBinding);
            }
        }

        let mut staged = self.clone();
        let mut changed = 0usize;
        for summary in summaries {
            let binding = bindings
                .get(&(summary.object_type, summary.object_instance))
                .ok_or(EventProcessorError::MissingOwsBinding)?;
            let was_changed = staged.ingest_ows_summary(
                initiating_device_instance,
                binding.process_identifier,
                binding.alarm_uuid.clone(),
                binding.notification_class,
                binding.priority_override,
                binding.message_text.clone(),
                binding.timestamp.clone(),
                summary,
            )?;
            if was_changed {
                changed += 1;
            }
        }
        staged.validate()?;
        *self = staged;
        Ok(changed)
    }

    fn remember_payload_digest(&mut self, digest: &str) {
        if self.seen_payload_digests.len() >= BACNET_EVENT_PROCESSOR_MAX_EVENT_DIGESTS {
            if let Some(oldest) = self.digest_order.pop_front() {
                self.seen_payload_digests.remove(&oldest);
            }
        }
        self.seen_payload_digests.insert(digest.to_owned());
        self.digest_order.push_back(digest.to_owned());
    }

    /// Niagara's hashed event buffer suppresses repeated event payloads even
    /// after the alarm's latest transition digest has changed.
    pub fn remove_resolved_alarm(
        &mut self,
        key: &AlarmCorrelationKey,
        expected_revision: u64,
    ) -> Result<StationAlarmRecord, EventProcessorError> {
        let record = self
            .alarms
            .get(key)
            .ok_or(EventProcessorError::UnknownAlarm)?;
        if record.revision != expected_revision {
            return Err(EventProcessorError::StaleRevision);
        }
        if record.current_state != AlarmEventState::Normal
            || !matches!(
                record.acknowledgement,
                AlarmAcknowledgementState::Acknowledged | AlarmAcknowledgementState::NotRequired
            )
        {
            return Err(EventProcessorError::AlarmNotResolved);
        }
        self.alarms
            .remove(key)
            .ok_or(EventProcessorError::UnknownAlarm)
    }

    pub fn get(&self, key: &AlarmCorrelationKey) -> Option<&StationAlarmRecord> {
        self.alarms.get(key)
    }

    /// Prepare Niagara AckAlarmRequest. The caller must resolve the current
    /// BACnet address for initiating_device_instance from the trusted registry
    /// immediately before dispatch and supply it here. No address means no APDU.
    pub fn prepare_acknowledgement(
        &mut self,
        key: &AlarmCorrelationKey,
        expected_revision: u64,
        current_device_address: Option<&str>,
        ack_source_device_instance: u32,
        ack_source_name: &str,
        ack_timestamp: AlarmEventTimestamp,
    ) -> Result<AcknowledgeAlarmRequest, EventProcessorError> {
        let record = self
            .alarms
            .get_mut(key)
            .ok_or(EventProcessorError::UnknownAlarm)?;
        if record.revision != expected_revision {
            return Err(EventProcessorError::StaleRevision);
        }
        match record.acknowledgement {
            AlarmAcknowledgementState::Required | AlarmAcknowledgementState::DispatchFailed => {}
            AlarmAcknowledgementState::NotRequired => {
                return Err(EventProcessorError::AcknowledgementNotRequired)
            }
            AlarmAcknowledgementState::DispatchPending => {
                return Err(EventProcessorError::AcknowledgementAlreadyPending)
            }
            AlarmAcknowledgementState::Acknowledged => {
                return Err(EventProcessorError::AcknowledgementAlreadyCompleted)
            }
        }
        let address = current_device_address
            .filter(|v| !v.trim().is_empty() && v.len() <= 256)
            .ok_or(EventProcessorError::InvalidDeviceAddress)?;
        if ack_source_device_instance > BACNET_MAX_EVENT_INSTANCE
            || ack_source_name.trim().is_empty()
            || ack_source_name.len() > 255
        {
            return Err(EventProcessorError::InvalidNotification);
        }
        ack_timestamp.validate()?;
        let request = AcknowledgeAlarmRequest {
            destination_device_instance: record.key.initiating_device_instance,
            destination_address: address.to_owned(),
            process_identifier: record.key.process_identifier,
            event_object_type: record.key.event_object_type,
            event_object_instance: record.key.event_object_instance,
            event_state_acknowledged: record.current_state,
            event_timestamp: record.last_seen.clone(),
            ack_source_device_instance,
            ack_source_name: ack_source_name.to_owned(),
            ack_timestamp,
        };
        let next_revision = record
            .revision
            .checked_add(1)
            .ok_or(EventProcessorError::RevisionOverflow)?;
        record.acknowledgement = AlarmAcknowledgementState::DispatchPending;
        record.revision = next_revision;
        Ok(request)
    }

    pub fn settle_acknowledgement(
        &mut self,
        key: &AlarmCorrelationKey,
        expected_revision: u64,
        accepted: bool,
    ) -> Result<u64, EventProcessorError> {
        let record = self
            .alarms
            .get_mut(key)
            .ok_or(EventProcessorError::UnknownAlarm)?;
        if record.revision != expected_revision {
            return Err(EventProcessorError::StaleRevision);
        }
        if record.acknowledgement != AlarmAcknowledgementState::DispatchPending {
            return Err(EventProcessorError::AcknowledgementAlreadyCompleted);
        }
        let next_revision = record
            .revision
            .checked_add(1)
            .ok_or(EventProcessorError::RevisionOverflow)?;
        record.acknowledgement = if accepted {
            AlarmAcknowledgementState::Acknowledged
        } else {
            AlarmAcknowledgementState::DispatchFailed
        };
        record.revision = next_revision;
        Ok(record.revision)
    }

    pub fn validate(&self) -> Result<(), EventProcessorError> {
        if self.alarms.len() > BACNET_EVENT_PROCESSOR_MAX_ALARMS
            || self.seen_payload_digests.len() > BACNET_EVENT_PROCESSOR_MAX_EVENT_DIGESTS
            || self.digest_order.len() != self.seen_payload_digests.len()
            || self.digest_order.iter().collect::<BTreeSet<_>>().len() != self.digest_order.len()
            || self.digest_order.iter().any(|digest| {
                !self.seen_payload_digests.contains(digest)
                    || digest.is_empty()
                    || digest.len() > 256
            })
        {
            return Err(EventProcessorError::CapacityExceeded);
        }
        for (key, record) in &self.alarms {
            key.validate()?;
            record.first_seen.validate()?;
            record.last_seen.validate()?;
            if key != &record.key
                || record.revision == 0
                || !(1..=16).contains(&record.priority)
                || record
                    .message_text
                    .as_ref()
                    .is_some_and(|v| v.len() > BACNET_EVENT_PROCESSOR_MAX_TEXT_BYTES)
                || record.last_payload_digest.is_empty()
                || record.last_payload_digest.len() > 256
            {
                return Err(EventProcessorError::InvalidNotification);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcknowledgeAlarmRequest {
    pub destination_device_instance: u32,
    /// Ephemeral address resolved from the current registry for this dispatch.
    pub destination_address: String,
    pub process_identifier: u32,
    pub event_object_type: u16,
    pub event_object_instance: u32,
    pub event_state_acknowledged: AlarmEventState,
    pub event_timestamp: AlarmEventTimestamp,
    pub ack_source_device_instance: u32,
    pub ack_source_name: String,
    pub ack_timestamp: AlarmEventTimestamp,
}

impl AcknowledgeAlarmRequest {
    pub fn worker_command(&self) -> &'static str {
        "acknowledge_alarm"
    }
}

/// Stable bounded fingerprint for the Niagara hashed event buffer. This is a
/// deduplication key only, not a cryptographic integrity or authentication tag.
fn stable_event_fingerprint(bytes: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_ows::{BacnetOwsEventStateFilter, BacnetOwsEventSummary};

    fn timestamp() -> AlarmEventTimestamp {
        AlarmEventTimestamp {
            year: 2026,
            month: 12,
            day: 28,
            weekday: 1,
            hour: 12,
            minute: 0,
            second: 0,
            hundredth: 0,
        }
    }

    fn summary(instance: u32) -> BacnetOwsEventSummary {
        BacnetOwsEventSummary {
            object_type: 0,
            object_instance: instance,
            event_state: BacnetOwsEventStateFilter::Offnormal,
            acknowledged_transitions: 0,
            notify_type: Some(0),
            event_enable: Some(7),
            priority: Some([4, 8, 16]),
            event_timestamps: Vec::new(),
            notification_class: Some(1),
        }
    }

    fn binding() -> BacnetOwsEventBinding {
        BacnetOwsEventBinding {
            process_identifier: 42,
            alarm_uuid: Some("enrollment-42".into()),
            notification_class: 1,
            priority_override: None,
            message_text: Some("OWS alarm".into()),
            timestamp: timestamp(),
        }
    }

    #[test]
    fn ows_page_requires_all_trusted_bindings_before_mutation() {
        let mut processor = BacnetEventProcessor::default();
        let mut bindings = BTreeMap::new();
        bindings.insert((0, 1), binding());
        let before = processor.clone();

        assert_eq!(
            processor.ingest_ows_page_atomic(100, &bindings, &[summary(1), summary(2)]),
            Err(EventProcessorError::MissingOwsBinding),
        );
        assert_eq!(processor, before);
    }

    #[test]
    fn ows_page_ingestion_commits_all_summaries_together() {
        let mut processor = BacnetEventProcessor::default();
        let mut bindings = BTreeMap::new();
        bindings.insert((0, 1), binding());
        bindings.insert((0, 2), binding());

        assert_eq!(
            processor.ingest_ows_page_atomic(100, &bindings, &[summary(1), summary(2)]),
            Ok(2),
        );
        assert_eq!(processor.alarms.len(), 2);
        processor.validate().unwrap();
    }
}

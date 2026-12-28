//! Niagara bacnetOws-rt job/config contracts, kept as a separate BACnet OWS
//! feature family. Core BACnet managers do not silently absorb OWS commands.
//!
//! Ports BGetESummConfig/BGetEnrollmentSummaryJob and
//! BGetEventInfoConfig/BGetEventInformationJob, including the Niagara
//! GetEventInformation -> GetAlarmSummary capability fallback.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BACNET_OWS_MAX_EVENT_SUMMARIES: usize = 4_096;

pub const BACNET_OWS_GET_ALARM_SUMMARY_SERVICE_CHOICE: u8 = 3;
pub const BACNET_OWS_GET_EVENT_INFORMATION_SERVICE_CHOICE: u8 = 29;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetOwsAcknowledgementFilter {
    All,
    Acknowledged,
    Unacknowledged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetOwsEventStateFilter {
    All,
    Offnormal,
    Fault,
    Normal,
    HighLimit,
    LowLimit,
    LifeSafetyAlarm,
    Other(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsPriorityFilter {
    pub min_priority: u8,
    pub max_priority: u8,
}

impl BacnetOwsPriorityFilter {
    pub fn validate(&self) -> Result<(), BacnetOwsError> {
        if !(1..=16).contains(&self.min_priority)
            || !(1..=16).contains(&self.max_priority)
            || self.min_priority > self.max_priority
        {
            return Err(BacnetOwsError::InvalidPriorityFilter);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsRecipientProcess {
    pub device_instance: u32,
    pub process_identifier: u32,
}

impl BacnetOwsRecipientProcess {
    pub fn validate(&self) -> Result<(), BacnetOwsError> {
        if self.device_instance > 4_194_302 {
            return Err(BacnetOwsError::InvalidRecipientProcess);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetGetEnrollmentSummaryConfig {
    pub remote_device_id: String,
    pub acknowledgement: BacnetOwsAcknowledgementFilter,
    pub enrollment: Option<BacnetOwsRecipientProcess>,
    pub event_state: Option<BacnetOwsEventStateFilter>,
    pub event_type: Option<u32>,
    pub priority: Option<BacnetOwsPriorityFilter>,
    pub notification_class: Option<u32>,
}

impl BacnetGetEnrollmentSummaryConfig {
    pub fn validate(&self) -> Result<(), BacnetOwsError> {
        if self.remote_device_id.is_empty()
            || self.remote_device_id.len() > 256
            || self.event_type.is_some_and(|event_type| event_type > 255)
            || self
                .notification_class
                .is_some_and(|instance| instance > 4_194_302)
        {
            return Err(BacnetOwsError::InvalidConfig);
        }
        if let Some(enrollment) = &self.enrollment {
            enrollment.validate()?;
        }
        if let Some(priority) = self.priority {
            priority.validate()?;
        }
        Ok(())
    }

    /// Explicit Niagara-compatible request arguments, preserving optional
    /// filters instead of silently converting "not used" to a concrete value.
    pub fn request(&self) -> Result<BacnetGetEnrollmentSummaryRequest, BacnetOwsError> {
        self.validate()?;
        Ok(BacnetGetEnrollmentSummaryRequest {
            remote_device_id: self.remote_device_id.clone(),
            acknowledgement: self.acknowledgement,
            enrollment: self.enrollment.clone(),
            event_state: self.event_state,
            event_type: self.event_type,
            priority: self.priority,
            notification_class: self.notification_class,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetGetEnrollmentSummaryRequest {
    pub remote_device_id: String,
    pub acknowledgement: BacnetOwsAcknowledgementFilter,
    pub enrollment: Option<BacnetOwsRecipientProcess>,
    pub event_state: Option<BacnetOwsEventStateFilter>,
    pub event_type: Option<u32>,
    pub priority: Option<BacnetOwsPriorityFilter>,
    pub notification_class: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetOwsEventInformationMode {
    GetEventInformation,
    GetAlarmSummaryFallback,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetGetEventInformationConfig {
    pub remote_device_id: String,
    /// Optional BACnet Object_Identifier selector; None requests all objects.
    pub object_identifier: Option<(u16, u32)>,
}

impl BacnetGetEventInformationConfig {
    pub fn validate(&self) -> Result<(), BacnetOwsError> {
        if self.remote_device_id.is_empty()
            || self.remote_device_id.len() > 256
            || self
                .object_identifier
                .is_some_and(|(kind, instance)| kind > 1_023 || instance > 4_194_302)
        {
            return Err(BacnetOwsError::InvalidConfig);
        }
        Ok(())
    }

    /// Mirrors BGetEventInformationJob.run(): prefer GetEventInformation;
    /// otherwise fall back to GetAlarmSummary when that service is supported.
    pub fn resolve_mode(
        &self,
        get_event_information_supported: bool,
        get_alarm_summary_supported: bool,
    ) -> Result<BacnetOwsEventInformationPlan, BacnetOwsError> {
        self.validate()?;
        let mode = if get_event_information_supported {
            BacnetOwsEventInformationMode::GetEventInformation
        } else if get_alarm_summary_supported {
            BacnetOwsEventInformationMode::GetAlarmSummaryFallback
        } else {
            BacnetOwsEventInformationMode::Unsupported
        };
        let service_choice = match mode {
            BacnetOwsEventInformationMode::GetEventInformation => {
                Some(BACNET_OWS_GET_EVENT_INFORMATION_SERVICE_CHOICE)
            }
            BacnetOwsEventInformationMode::GetAlarmSummaryFallback => {
                Some(BACNET_OWS_GET_ALARM_SUMMARY_SERVICE_CHOICE)
            }
            BacnetOwsEventInformationMode::Unsupported => None,
        };
        Ok(BacnetOwsEventInformationPlan {
            remote_device_id: self.remote_device_id.clone(),
            object_identifier: self.object_identifier,
            mode,
            service_choice,
            process_event_summaries_into_station: mode
                != BacnetOwsEventInformationMode::Unsupported,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsEventInformationPlan {
    pub remote_device_id: String,
    pub object_identifier: Option<(u16, u32)>,
    pub mode: BacnetOwsEventInformationMode,
    pub service_choice: Option<u8>,
    /// Niagara feeds each returned NEventSummary into BEventHandler.
    pub process_event_summaries_into_station: bool,
}

impl BacnetOwsEventInformationPlan {
    pub const fn worker_command(&self) -> Option<&'static str> {
        match self.mode {
            BacnetOwsEventInformationMode::GetEventInformation => Some("ows_get_event_information"),
            BacnetOwsEventInformationMode::GetAlarmSummaryFallback => Some("ows_get_alarm_summary"),
            BacnetOwsEventInformationMode::Unsupported => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsNetworkConfig {
    pub local_device_component_id: String,
    pub write_worker_enabled: bool,
    pub licensed: bool,
    pub generation: u64,
}

impl BacnetOwsNetworkConfig {
    pub fn validate_start(&self) -> Result<(), BacnetOwsError> {
        if self.local_device_component_id.is_empty()
            || self.local_device_component_id.len() > 256
            || self.generation == 0
        {
            return Err(BacnetOwsError::InvalidNetworkConfig);
        }
        if !self.licensed {
            return Err(BacnetOwsError::LicenseRequired);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetOwsError {
    InvalidConfig,
    InvalidPriorityFilter,
    InvalidRecipientProcess,
    InvalidNetworkConfig,
    LicenseRequired,
    StaleGeneration,
    WrongPhase,
    InvalidEventSummary,
    InvalidEnrollmentSummary,
    DuplicateEventSummary,
    EventCapacityExceeded,
    InvalidContinuation,
    InvalidWorkerResponse,
}

/// Typed Station representation of BACnet NEventSummary returned by
/// GetEventInformation or GetAlarmSummary. Event timestamps and ACK state are
/// preserved; OWS does not manufacture EventNotification messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsEventSummary {
    pub object_type: u16,
    pub object_instance: u32,
    pub event_state: BacnetOwsEventStateFilter,
    /// BACnet Acked_Transitions bit string, three transition bits.
    pub acknowledged_transitions: u8,
    pub notify_type: Option<u8>,
    pub event_enable: Option<u8>,
    pub priority: Option<[u8; 3]>,
    pub event_timestamps: Vec<String>,
    pub notification_class: Option<u32>,
}

impl BacnetOwsEventSummary {
    pub fn validate(&self) -> Result<(), BacnetOwsError> {
        if self.object_type > 1_023
            || self.object_instance > 4_194_302
            || self.acknowledged_transitions & !0x07 != 0
            || self.event_state == BacnetOwsEventStateFilter::All
            || self.notify_type.is_some_and(|v| v > 2)
            || self.event_enable.is_some_and(|v| v & !0x07 != 0)
            || self
                .priority
                .is_some_and(|values| values.iter().any(|p| !(1..=16).contains(p)))
            || (!self.event_timestamps.is_empty() && self.event_timestamps.len() != 3)
            || self
                .event_timestamps
                .iter()
                .any(|value| value.is_empty() || value.len() > 128)
            || self.notification_class.is_some_and(|v| v > 4_194_302)
        {
            return Err(BacnetOwsError::InvalidEventSummary);
        }
        Ok(())
    }

    fn current_transition_bit(&self) -> u8 {
        match self.event_state {
            BacnetOwsEventStateFilter::Offnormal
            | BacnetOwsEventStateFilter::HighLimit
            | BacnetOwsEventStateFilter::LowLimit
            | BacnetOwsEventStateFilter::LifeSafetyAlarm => 0x01,
            BacnetOwsEventStateFilter::Fault => 0x02,
            BacnetOwsEventStateFilter::Normal => 0x04,
            BacnetOwsEventStateFilter::All | BacnetOwsEventStateFilter::Other(_) => 0,
        }
    }

    pub fn is_acknowledged(&self) -> bool {
        let bit = self.current_transition_bit();
        bit != 0 && self.acknowledged_transitions & bit != 0
    }

    pub fn priority_for_current_state(&self) -> Option<u8> {
        let index = match self.event_state {
            BacnetOwsEventStateFilter::Offnormal
            | BacnetOwsEventStateFilter::HighLimit
            | BacnetOwsEventStateFilter::LowLimit
            | BacnetOwsEventStateFilter::LifeSafetyAlarm => 0,
            BacnetOwsEventStateFilter::Fault => 1,
            BacnetOwsEventStateFilter::Normal => 2,
            BacnetOwsEventStateFilter::All | BacnetOwsEventStateFilter::Other(_) => return None,
        };
        self.priority?.get(index).copied()
    }

    pub fn matches_filters(
        &self,
        acknowledgement: BacnetOwsAcknowledgementFilter,
        state: Option<BacnetOwsEventStateFilter>,
        priority: Option<BacnetOwsPriorityFilter>,
    ) -> bool {
        let ack_match = match acknowledgement {
            BacnetOwsAcknowledgementFilter::All => true,
            BacnetOwsAcknowledgementFilter::Acknowledged => self.is_acknowledged(),
            BacnetOwsAcknowledgementFilter::Unacknowledged => !self.is_acknowledged(),
        };
        let state_match = state.map_or(true, |value| {
            value == BacnetOwsEventStateFilter::All || value == self.event_state
        });
        let priority_match = priority.map_or(true, |range| {
            self.priority_for_current_state()
                .is_some_and(|p| (range.min_priority..=range.max_priority).contains(&p))
        });
        ack_match && state_match && priority_match
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetOwsEventQueryPhase {
    Ready,
    Reading,
    Complete,
    Unsupported,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsGetEventInformationRequest {
    pub remote_device_id: String,
    pub last_received_object_identifier: Option<(u16, u32)>,
    pub generation: u64,
    pub device_instance: u32,
    pub timeout_ms: u32,
}

impl BacnetOwsGetEventInformationRequest {
    pub fn worker_payload(&self) -> Result<serde_json::Value, BacnetOwsError> {
        if self.device_instance > 4_194_302 || !(100..=30_000).contains(&self.timeout_ms) {
            return Err(BacnetOwsError::InvalidConfig);
        }
        let mut payload = serde_json::json!({
            "device_instance": self.device_instance,
            "timeout_ms": self.timeout_ms,
        });
        if let Some((object_type, instance)) = self.last_received_object_identifier {
            payload["last_received_object_identifier"] = serde_json::json!({
                "object_type": object_type,
                "instance": instance,
            });
        }
        Ok(payload)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsEventQuery {
    pub plan: BacnetOwsEventInformationPlan,
    pub generation: u64,
    pub phase: BacnetOwsEventQueryPhase,
    pub last_received_object_identifier: Option<(u16, u32)>,
    pub summaries: BTreeMap<(u16, u32), BacnetOwsEventSummary>,
    pub more_events: bool,
    pub page_count: u32,
}

impl BacnetOwsEventQuery {
    pub fn new(
        plan: BacnetOwsEventInformationPlan,
        generation: u64,
    ) -> Result<Self, BacnetOwsError> {
        if generation == 0 {
            return Err(BacnetOwsError::InvalidNetworkConfig);
        }
        let phase = if plan.mode == BacnetOwsEventInformationMode::Unsupported {
            BacnetOwsEventQueryPhase::Unsupported
        } else {
            BacnetOwsEventQueryPhase::Ready
        };
        Ok(Self {
            plan,
            generation,
            phase,
            last_received_object_identifier: None,
            summaries: BTreeMap::new(),
            more_events: true,
            page_count: 0,
        })
    }

    /// Construct the next confirmed-service request. The continuation
    /// identifier is the last object returned by the previous page.
    pub fn next_request(
        &mut self,
        active_generation: u64,
        device_instance: u32,
        timeout_ms: u32,
    ) -> Result<BacnetOwsGetEventInformationRequest, BacnetOwsError> {
        self.check_generation(active_generation)?;
        if self.phase != BacnetOwsEventQueryPhase::Ready
            && self.phase != BacnetOwsEventQueryPhase::Reading
        {
            return Err(BacnetOwsError::WrongPhase);
        }
        if self.plan.mode != BacnetOwsEventInformationMode::GetEventInformation {
            return Err(BacnetOwsError::WrongPhase);
        }
        if !self.more_events && self.page_count > 0 {
            return Err(BacnetOwsError::WrongPhase);
        }
        if device_instance > 4_194_302 || !(100..=30_000).contains(&timeout_ms) {
            return Err(BacnetOwsError::InvalidConfig);
        }
        self.phase = BacnetOwsEventQueryPhase::Reading;
        Ok(BacnetOwsGetEventInformationRequest {
            remote_device_id: self.plan.remote_device_id.clone(),
            last_received_object_identifier: self.last_received_object_identifier,
            generation: self.generation,
            device_instance,
            timeout_ms,
        })
    }

    pub fn accept_event_information_worker_response(
        &mut self,
        active_generation: u64,
        payload: &serde_json::Value,
    ) -> Result<bool, BacnetOwsError> {
        if payload
            .get("service_choice")
            .and_then(serde_json::Value::as_u64)
            != Some(29)
        {
            return Err(BacnetOwsError::InvalidWorkerResponse);
        }
        let more_events = payload
            .get("more_events")
            .and_then(serde_json::Value::as_bool)
            .ok_or(BacnetOwsError::InvalidWorkerResponse)?;
        let values = payload
            .get("events")
            .and_then(serde_json::Value::as_array)
            .ok_or(BacnetOwsError::InvalidWorkerResponse)?;
        if payload
            .get("event_count")
            .and_then(serde_json::Value::as_u64)
            != Some(values.len() as u64)
        {
            return Err(BacnetOwsError::InvalidWorkerResponse);
        }
        let summaries: Vec<BacnetOwsEventSummary> = values
            .iter()
            .cloned()
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()
            .map_err(|_| BacnetOwsError::InvalidWorkerResponse)?;
        self.accept_event_information_page(active_generation, &summaries, more_events)
    }

    pub fn accept_event_information_page(
        &mut self,
        active_generation: u64,
        summaries: &[BacnetOwsEventSummary],
        more_events: bool,
    ) -> Result<bool, BacnetOwsError> {
        self.check_generation(active_generation)?;
        if self.phase != BacnetOwsEventQueryPhase::Reading
            || self.plan.mode != BacnetOwsEventInformationMode::GetEventInformation
            || summaries.len() > 256
            || (more_events && summaries.is_empty())
        {
            return Err(BacnetOwsError::WrongPhase);
        }
        let next_page_count = self
            .page_count
            .checked_add(1)
            .ok_or(BacnetOwsError::EventCapacityExceeded)?;
        let mut previous = self.last_received_object_identifier;
        let mut staged = Vec::with_capacity(summaries.len());
        for summary in summaries {
            summary.validate()?;
            let id = (summary.object_type, summary.object_instance);
            if previous.is_some_and(|last| id <= last) {
                return Err(BacnetOwsError::InvalidContinuation);
            }
            previous = Some(id);
            staged.push((id, summary.clone()));
        }
        let additional = staged
            .iter()
            .filter(|(id, _)| !self.summaries.contains_key(id))
            .count();
        if self.summaries.len().saturating_add(additional) > BACNET_OWS_MAX_EVENT_SUMMARIES {
            return Err(BacnetOwsError::EventCapacityExceeded);
        }
        for (id, summary) in staged {
            if self.summaries.insert(id, summary).is_some() {
                return Err(BacnetOwsError::DuplicateEventSummary);
            }
        }
        if let Some((id, _)) = self.summaries.iter().next_back() {
            self.last_received_object_identifier = Some(*id);
        }
        self.page_count = next_page_count;
        self.more_events = more_events;
        self.phase = if more_events {
            BacnetOwsEventQueryPhase::Ready
        } else {
            BacnetOwsEventQueryPhase::Complete
        };
        Ok(!more_events)
    }

    /// GetAlarmSummary is a single fallback service in Niagara's OWS path.
    pub fn next_alarm_summary_worker_payload(
        &mut self,
        active_generation: u64,
        device_instance: u32,
        timeout_ms: u32,
    ) -> Result<serde_json::Value, BacnetOwsError> {
        self.check_generation(active_generation)?;
        if self.phase != BacnetOwsEventQueryPhase::Ready
            || self.plan.mode != BacnetOwsEventInformationMode::GetAlarmSummaryFallback
            || device_instance > 4_194_302
            || !(100..=30_000).contains(&timeout_ms)
        {
            return Err(BacnetOwsError::WrongPhase);
        }
        self.phase = BacnetOwsEventQueryPhase::Reading;
        Ok(serde_json::json!({
            "device_instance": device_instance,
            "timeout_ms": timeout_ms,
        }))
    }

    pub fn accept_alarm_summary(
        &mut self,
        active_generation: u64,
        summaries: &[BacnetOwsEventSummary],
    ) -> Result<(), BacnetOwsError> {
        self.check_generation(active_generation)?;
        if !matches!(
            self.phase,
            BacnetOwsEventQueryPhase::Ready | BacnetOwsEventQueryPhase::Reading
        ) || self.plan.mode != BacnetOwsEventInformationMode::GetAlarmSummaryFallback
            || summaries.len() > BACNET_OWS_MAX_EVENT_SUMMARIES
        {
            return Err(BacnetOwsError::WrongPhase);
        }
        let mut staged = BTreeMap::new();
        for summary in summaries {
            summary.validate()?;
            let id = (summary.object_type, summary.object_instance);
            if staged.insert(id, summary.clone()).is_some() {
                return Err(BacnetOwsError::DuplicateEventSummary);
            }
        }
        self.summaries = staged;
        self.more_events = false;
        self.page_count = 1;
        self.phase = BacnetOwsEventQueryPhase::Complete;
        Ok(())
    }

    pub fn accept_alarm_summary_worker_response(
        &mut self,
        active_generation: u64,
        payload: &serde_json::Value,
    ) -> Result<(), BacnetOwsError> {
        if payload
            .get("service_choice")
            .and_then(serde_json::Value::as_u64)
            != Some(3)
        {
            return Err(BacnetOwsError::InvalidWorkerResponse);
        }
        let values = payload
            .get("events")
            .and_then(serde_json::Value::as_array)
            .ok_or(BacnetOwsError::InvalidWorkerResponse)?;
        if payload
            .get("event_count")
            .and_then(serde_json::Value::as_u64)
            != Some(values.len() as u64)
        {
            return Err(BacnetOwsError::InvalidWorkerResponse);
        }
        let summaries: Vec<BacnetOwsEventSummary> = values
            .iter()
            .cloned()
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()
            .map_err(|_| BacnetOwsError::InvalidWorkerResponse)?;
        self.accept_alarm_summary(active_generation, &summaries)
    }

    pub fn filtered_summaries(
        &self,
        acknowledgement: BacnetOwsAcknowledgementFilter,
        state: Option<BacnetOwsEventStateFilter>,
        priority: Option<BacnetOwsPriorityFilter>,
    ) -> Vec<&BacnetOwsEventSummary> {
        self.summaries
            .values()
            .filter(|summary| {
                let selected_object = self.plan.object_identifier.map_or(true, |id| {
                    id == (summary.object_type, summary.object_instance)
                });
                selected_object && summary.matches_filters(acknowledgement, state, priority)
            })
            .collect()
    }

    /// Niagara falls back to GetAlarmSummary only when the peer explicitly
    /// rejects GetEventInformation as unsupported; timeouts and malformed ACKs
    /// remain failures and are not disguised as a successful fallback.
    pub fn fallback_to_alarm_summary(
        &mut self,
        active_generation: u64,
        service_unsupported: bool,
    ) -> Result<(), BacnetOwsError> {
        self.check_generation(active_generation)?;
        if !service_unsupported
            || self.plan.mode != BacnetOwsEventInformationMode::GetEventInformation
            || self.phase != BacnetOwsEventQueryPhase::Reading
        {
            return Err(BacnetOwsError::WrongPhase);
        }
        self.plan.mode = BacnetOwsEventInformationMode::GetAlarmSummaryFallback;
        self.phase = BacnetOwsEventQueryPhase::Ready;
        self.last_received_object_identifier = None;
        self.summaries.clear();
        self.more_events = true;
        self.page_count = 0;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), BacnetOwsError> {
        if self.generation == 0
            || self.summaries.len() > BACNET_OWS_MAX_EVENT_SUMMARIES
            || self.page_count > BACNET_OWS_MAX_EVENT_SUMMARIES as u32
        {
            return Err(BacnetOwsError::InvalidWorkerResponse);
        }
        if self.plan.mode == BacnetOwsEventInformationMode::Unsupported
            && self.phase != BacnetOwsEventQueryPhase::Unsupported
        {
            return Err(BacnetOwsError::WrongPhase);
        }
        for (id, summary) in &self.summaries {
            summary.validate()?;
            if *id != (summary.object_type, summary.object_instance) {
                return Err(BacnetOwsError::InvalidEventSummary);
            }
        }
        if let Some(last) = self.summaries.keys().next_back() {
            if self.last_received_object_identifier != Some(*last) {
                return Err(BacnetOwsError::InvalidContinuation);
            }
        } else if self.last_received_object_identifier.is_some() {
            return Err(BacnetOwsError::InvalidContinuation);
        }
        if self.phase == BacnetOwsEventQueryPhase::Complete && self.more_events {
            return Err(BacnetOwsError::WrongPhase);
        }
        if self.phase == BacnetOwsEventQueryPhase::Cancelled && self.more_events {
            return Err(BacnetOwsError::WrongPhase);
        }
        if self.phase == BacnetOwsEventQueryPhase::Unsupported
            && self.plan.mode != BacnetOwsEventInformationMode::Unsupported
        {
            return Err(BacnetOwsError::WrongPhase);
        }
        Ok(())
    }

    pub fn cancel(&mut self, active_generation: u64) -> Result<(), BacnetOwsError> {
        self.check_generation(active_generation)?;
        if matches!(
            self.phase,
            BacnetOwsEventQueryPhase::Complete
                | BacnetOwsEventQueryPhase::Unsupported
                | BacnetOwsEventQueryPhase::Cancelled
        ) {
            return Err(BacnetOwsError::WrongPhase);
        }
        self.phase = BacnetOwsEventQueryPhase::Cancelled;
        self.more_events = false;
        Ok(())
    }

    fn check_generation(&self, active_generation: u64) -> Result<(), BacnetOwsError> {
        if self.generation != active_generation {
            Err(BacnetOwsError::StaleGeneration)
        } else {
            Ok(())
        }
    }
}

/// One BACnet EnrollmentSummary returned by GetEnrollmentSummary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsEnrollmentSummary {
    pub enrollment_object_type: u16,
    pub enrollment_object_instance: u32,
    pub event_type: u32,
    pub event_state: BacnetOwsEventStateFilter,
    pub priority: u8,
    pub notification_class: u32,
}

impl BacnetOwsEnrollmentSummary {
    pub fn validate(&self) -> Result<(), BacnetOwsError> {
        if self.enrollment_object_type > 1_023
            || self.enrollment_object_instance > 4_194_302
            || self.event_type > 255
            || !(1..=16).contains(&self.priority)
            || self.notification_class > 4_194_302
        {
            return Err(BacnetOwsError::InvalidEnrollmentSummary);
        }
        Ok(())
    }

    pub fn matches_config(&self, config: &BacnetGetEnrollmentSummaryConfig) -> bool {
        let event_state = config.event_state.map_or(true, |v| {
            v == BacnetOwsEventStateFilter::All || v == self.event_state
        });
        let event_type = config.event_type.map_or(true, |v| v == self.event_type);
        let priority = config.priority.map_or(true, |v| {
            (v.min_priority..=v.max_priority).contains(&self.priority)
        });
        let notification_class = config
            .notification_class
            .map_or(true, |v| v == self.notification_class);
        event_state && event_type && priority && notification_class
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetOwsEnrollmentQueryPhase {
    Ready,
    Complete,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsEnrollmentSummaryQuery {
    pub config: BacnetGetEnrollmentSummaryConfig,
    pub generation: u64,
    pub phase: BacnetOwsEnrollmentQueryPhase,
    pub summaries: BTreeMap<(u16, u32), BacnetOwsEnrollmentSummary>,
}

impl BacnetOwsEnrollmentSummaryQuery {
    pub fn new(
        config: BacnetGetEnrollmentSummaryConfig,
        generation: u64,
    ) -> Result<Self, BacnetOwsError> {
        config.validate()?;
        if generation == 0 {
            return Err(BacnetOwsError::InvalidNetworkConfig);
        }
        Ok(Self {
            config,
            generation,
            phase: BacnetOwsEnrollmentQueryPhase::Ready,
            summaries: BTreeMap::new(),
        })
    }

    /// Commit the complete confirmed GetEnrollmentSummary ACK atomically.
    pub fn accept_response(
        &mut self,
        active_generation: u64,
        summaries: &[BacnetOwsEnrollmentSummary],
    ) -> Result<(), BacnetOwsError> {
        if self.generation != active_generation {
            return Err(BacnetOwsError::StaleGeneration);
        }
        if self.phase != BacnetOwsEnrollmentQueryPhase::Ready {
            return Err(BacnetOwsError::WrongPhase);
        }
        if summaries.len() > BACNET_OWS_MAX_EVENT_SUMMARIES {
            return Err(BacnetOwsError::EventCapacityExceeded);
        }
        let mut staged = BTreeMap::new();
        for summary in summaries {
            summary.validate()?;
            let id = (
                summary.enrollment_object_type,
                summary.enrollment_object_instance,
            );
            if staged.insert(id, summary.clone()).is_some() {
                return Err(BacnetOwsError::DuplicateEventSummary);
            }
        }
        self.summaries = staged;
        self.phase = BacnetOwsEnrollmentQueryPhase::Complete;
        Ok(())
    }

    pub fn filtered_summaries(&self) -> Vec<&BacnetOwsEnrollmentSummary> {
        self.summaries
            .values()
            .filter(|summary| summary.matches_config(&self.config))
            .collect()
    }

    pub fn validate(&self) -> Result<(), BacnetOwsError> {
        self.config.validate()?;
        if self.generation == 0 || self.summaries.len() > BACNET_OWS_MAX_EVENT_SUMMARIES {
            return Err(BacnetOwsError::InvalidWorkerResponse);
        }
        for (id, summary) in &self.summaries {
            summary.validate()?;
            if *id
                != (
                    summary.enrollment_object_type,
                    summary.enrollment_object_instance,
                )
            {
                return Err(BacnetOwsError::InvalidEnrollmentSummary);
            }
        }
        if self.phase == BacnetOwsEnrollmentQueryPhase::Complete
            && self.summaries.len() > BACNET_OWS_MAX_EVENT_SUMMARIES
        {
            return Err(BacnetOwsError::EventCapacityExceeded);
        }
        Ok(())
    }

    pub fn cancel(&mut self, active_generation: u64) -> Result<(), BacnetOwsError> {
        if self.generation != active_generation {
            return Err(BacnetOwsError::StaleGeneration);
        }
        if self.phase != BacnetOwsEnrollmentQueryPhase::Ready {
            return Err(BacnetOwsError::WrongPhase);
        }
        self.phase = BacnetOwsEnrollmentQueryPhase::Cancelled;
        Ok(())
    }
}

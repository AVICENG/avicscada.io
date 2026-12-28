//! Niagara bacnetOws-rt job/config contracts, kept as a separate BACnet OWS
//! feature family. Core BACnet managers do not silently absorb OWS commands.
//!
//! Ports BGetESummConfig/BGetEnrollmentSummaryJob and
//! BGetEventInfoConfig/BGetEventInformationJob, including the Niagara
//! GetEventInformation -> GetAlarmSummary capability fallback.
use serde::{Deserialize, Serialize};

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
        if self.remote_device_id.is_empty() || self.remote_device_id.len() > 256
            || self.event_type.is_some_and(|event_type| event_type > 255)
            || self.notification_class.is_some_and(|instance| instance > 4_194_302)
        {
            return Err(BacnetOwsError::InvalidConfig);
        }
        if let Some(enrollment) = &self.enrollment { enrollment.validate()?; }
        if let Some(priority) = self.priority { priority.validate()?; }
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
        if self.remote_device_id.is_empty() || self.remote_device_id.len() > 256
            || self.object_identifier.is_some_and(|(kind, instance)| kind > 1_023 || instance > 4_194_302)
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
            BacnetOwsEventInformationMode::GetEventInformation => Some(BACNET_OWS_GET_EVENT_INFORMATION_SERVICE_CHOICE),
            BacnetOwsEventInformationMode::GetAlarmSummaryFallback => Some(BACNET_OWS_GET_ALARM_SUMMARY_SERVICE_CHOICE),
            BacnetOwsEventInformationMode::Unsupported => None,
        };
        Ok(BacnetOwsEventInformationPlan {
            remote_device_id: self.remote_device_id.clone(),
            object_identifier: self.object_identifier,
            mode,
            service_choice,
            process_event_summaries_into_station: mode != BacnetOwsEventInformationMode::Unsupported,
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
}

//! Niagara OWS GetEventInformation / GetAlarmSummary query lifecycle.
//!
//! Rust owns query intent, paging and Station interpretation. The C worker
//! receives only a validated BACnet service choice and performs APDU transport
//! and decoding. The returned JSON is validated here before Station consumes it.

use crate::bacnet_server_contract::BacnetObjectId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const BACNET_GET_ALARM_SUMMARY_SERVICE_CHOICE: u8 = 3;
pub const BACNET_GET_EVENT_INFORMATION_SERVICE_CHOICE: u8 = 29;
pub const BACNET_OWS_MAX_EVENT_SUMMARIES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetOwsEventQueryKind {
    GetEventInformation,
    GetAlarmSummary,
}

impl BacnetOwsEventQueryKind {
    pub fn service_choice(self) -> u8 {
        match self {
            Self::GetEventInformation => BACNET_GET_EVENT_INFORMATION_SERVICE_CHOICE,
            Self::GetAlarmSummary => BACNET_GET_ALARM_SUMMARY_SERVICE_CHOICE,
        }
    }

    pub fn worker_command(self) -> &'static str {
        match self {
            Self::GetEventInformation => "ows_get_event_information",
            Self::GetAlarmSummary => "ows_get_alarm_summary",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsEventQueryPlan {
    pub kind: BacnetOwsEventQueryKind,
    pub device_instance: u32,
    pub station_generation: u64,
    pub timeout_ms: u32,
    pub last_received_object_identifier: Option<BacnetObjectId>,
}

impl BacnetOwsEventQueryPlan {
    pub fn validate(&self) -> Result<(), BacnetOwsEventQueryError> {
        if self.device_instance > 4_194_302
            || self.station_generation == 0
            || !(100..=30_000).contains(&self.timeout_ms)
        {
            return Err(BacnetOwsEventQueryError::InvalidPlan);
        }
        match (self.kind, self.last_received_object_identifier) {
            (BacnetOwsEventQueryKind::GetAlarmSummary, Some(_)) => {
                Err(BacnetOwsEventQueryError::InvalidContinuation)
            }
            (_, Some(object)) if object.object_type > 1_023 || object.instance > 4_194_302 => {
                Err(BacnetOwsEventQueryError::InvalidContinuation)
            }
            _ => Ok(()),
        }
    }

    pub fn worker_payload(&self) -> Result<Value, BacnetOwsEventQueryError> {
        self.validate()?;
        let mut payload = serde_json::json!({
            "device_instance": self.device_instance,
            "timeout_ms": self.timeout_ms,
        });
        if let Some(object) = self.last_received_object_identifier {
            payload["last_received_object_identifier"] = serde_json::json!({
                "object_type": object.object_type,
                "instance": object.instance,
            });
        }
        Ok(payload)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetOwsEventState {
    Normal,
    Fault,
    Offnormal,
    HighLimit,
    LowLimit,
    LifeSafetyAlarm,
    Other(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsEventSnapshot {
    pub object_identifier: BacnetObjectId,
    pub event_state: BacnetOwsEventState,
    pub acknowledged_transitions: u8,
    pub notify_type: Option<u8>,
    pub event_enable: Option<u8>,
    pub priority: Option<[u8; 3]>,
    pub event_timestamps: Vec<String>,
}

impl BacnetOwsEventSnapshot {
    fn from_json(
        value: &Value,
        kind: BacnetOwsEventQueryKind,
    ) -> Result<Self, BacnetOwsEventQueryError> {
        let object_type = json_u64(value, "object_type")?;
        let object_instance = json_u64(value, "object_instance")?;
        if object_type > 1_023 || object_instance > 4_194_302 {
            return Err(BacnetOwsEventQueryError::InvalidResponse);
        }
        let event_state_value = value
            .get("event_state")
            .ok_or(BacnetOwsEventQueryError::InvalidResponse)?;
        let event_state = match event_state_value {
            Value::String(name) => match name.as_str() {
                "normal" => BacnetOwsEventState::Normal,
                "fault" => BacnetOwsEventState::Fault,
                "offnormal" => BacnetOwsEventState::Offnormal,
                "high_limit" => BacnetOwsEventState::HighLimit,
                "low_limit" => BacnetOwsEventState::LowLimit,
                "life_safety_alarm" => BacnetOwsEventState::LifeSafetyAlarm,
                _ => return Err(BacnetOwsEventQueryError::InvalidResponse),
            },
            Value::Object(map) if map.len() == 1 => {
                let other = map
                    .get("other")
                    .and_then(Value::as_u64)
                    .filter(|value| *value <= u32::MAX as u64)
                    .ok_or(BacnetOwsEventQueryError::InvalidResponse)?;
                BacnetOwsEventState::Other(other as u32)
            }
            _ => return Err(BacnetOwsEventQueryError::InvalidResponse),
        };
        let acknowledged_transitions = json_u64(value, "acknowledged_transitions")?;
        if acknowledged_transitions > 0x07 {
            return Err(BacnetOwsEventQueryError::InvalidResponse);
        }
        let notify_type = optional_u8(value, "notify_type")?;
        let event_enable = optional_u8(value, "event_enable")?;
        if notify_type.is_some_and(|value| value > 2) || event_enable.is_some_and(|value| value > 7)
        {
            return Err(BacnetOwsEventQueryError::InvalidResponse);
        }
        let priority = match value.get("priority") {
            Some(Value::Array(values)) => {
                if values.len() != 3 {
                    return Err(BacnetOwsEventQueryError::InvalidResponse);
                }
                let mut parsed = [0u8; 3];
                for (index, value) in values.iter().enumerate() {
                    let priority = value
                        .as_u64()
                        .filter(|value| (1..=16).contains(value))
                        .ok_or(BacnetOwsEventQueryError::InvalidResponse)?;
                    parsed[index] = priority as u8;
                }
                Some(parsed)
            }
            Some(Value::Null) | None => None,
            _ => return Err(BacnetOwsEventQueryError::InvalidResponse),
        };
        let timestamps = value
            .get("event_timestamps")
            .and_then(Value::as_array)
            .ok_or(BacnetOwsEventQueryError::InvalidResponse)?;
        let event_timestamps = timestamps
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .filter(|text| !text.is_empty() && text.len() <= 128)
                    .map(str::to_owned)
                    .ok_or(BacnetOwsEventQueryError::InvalidResponse)
            })
            .collect::<Result<Vec<_>, _>>()?;
        match kind {
            BacnetOwsEventQueryKind::GetEventInformation
                if notify_type.is_none()
                    || event_enable.is_none()
                    || priority.is_none()
                    || event_timestamps.len() != 3 =>
            {
                return Err(BacnetOwsEventQueryError::InvalidResponse)
            }
            BacnetOwsEventQueryKind::GetAlarmSummary
                if notify_type.is_some()
                    || event_enable.is_some()
                    || priority.is_some()
                    || !event_timestamps.is_empty() =>
            {
                return Err(BacnetOwsEventQueryError::InvalidResponse)
            }
            _ => {}
        }
        Ok(Self {
            object_identifier: BacnetObjectId {
                object_type: object_type as u16,
                instance: object_instance as u32,
            },
            event_state,
            acknowledged_transitions: acknowledged_transitions as u8,
            notify_type,
            event_enable,
            priority,
            event_timestamps,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetOwsEventQueryResult {
    pub kind: BacnetOwsEventQueryKind,
    pub device_instance: u32,
    pub station_generation: u64,
    pub event_count: u16,
    pub more_events: bool,
    pub events: Vec<BacnetOwsEventSnapshot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetOwsEventQueryError {
    InvalidPlan,
    InvalidContinuation,
    InvalidResponse,
    ResponseLimitExceeded,
    WrongDevice,
    WrongService,
    InvalidPage,
    StaleGeneration,
}

impl BacnetOwsEventQueryResult {
    pub fn from_worker_json(
        value: &Value,
        expected_kind: BacnetOwsEventQueryKind,
        expected_device_instance: u32,
        expected_station_generation: u64,
    ) -> Result<Self, BacnetOwsEventQueryError> {
        if expected_station_generation == 0 || expected_device_instance > 4_194_302 {
            return Err(BacnetOwsEventQueryError::InvalidPlan);
        }
        let device_instance = json_u64(value, "device_instance")?;
        if device_instance != u64::from(expected_device_instance) {
            return Err(BacnetOwsEventQueryError::WrongDevice);
        }
        let service_choice = json_u64(value, "service_choice")?;
        if service_choice != u64::from(expected_kind.service_choice()) {
            return Err(BacnetOwsEventQueryError::WrongService);
        }
        let event_count = json_u64(value, "event_count")?;
        if event_count > BACNET_OWS_MAX_EVENT_SUMMARIES as u64 {
            return Err(BacnetOwsEventQueryError::ResponseLimitExceeded);
        }
        let more_events = value
            .get("more_events")
            .and_then(Value::as_bool)
            .ok_or(BacnetOwsEventQueryError::InvalidResponse)?;
        let rows = value
            .get("events")
            .and_then(Value::as_array)
            .ok_or(BacnetOwsEventQueryError::InvalidResponse)?;
        if rows.len() != event_count as usize || rows.len() > BACNET_OWS_MAX_EVENT_SUMMARIES {
            return Err(BacnetOwsEventQueryError::InvalidResponse);
        }
        if expected_kind == BacnetOwsEventQueryKind::GetAlarmSummary && more_events {
            return Err(BacnetOwsEventQueryError::InvalidPage);
        }
        let events = rows
            .iter()
            .map(|row| BacnetOwsEventSnapshot::from_json(row, expected_kind))
            .collect::<Result<Vec<_>, _>>()?;
        let mut seen = std::collections::BTreeSet::new();
        if events
            .iter()
            .any(|event| !seen.insert(event.object_identifier))
        {
            return Err(BacnetOwsEventQueryError::InvalidResponse);
        }
        Ok(Self {
            kind: expected_kind,
            device_instance: expected_device_instance,
            station_generation: expected_station_generation,
            event_count: event_count as u16,
            more_events,
            events,
        })
    }

    pub fn ensure_current_generation(
        &self,
        current_generation: u64,
    ) -> Result<(), BacnetOwsEventQueryError> {
        if current_generation == 0 || current_generation != self.station_generation {
            return Err(BacnetOwsEventQueryError::StaleGeneration);
        }
        Ok(())
    }

    pub fn next_page_plan(
        &self,
        timeout_ms: u32,
    ) -> Result<Option<BacnetOwsEventQueryPlan>, BacnetOwsEventQueryError> {
        if self.kind != BacnetOwsEventQueryKind::GetEventInformation || !self.more_events {
            return Ok(None);
        }
        let last = self
            .events
            .last()
            .ok_or(BacnetOwsEventQueryError::InvalidPage)?;
        let plan = BacnetOwsEventQueryPlan {
            kind: BacnetOwsEventQueryKind::GetEventInformation,
            device_instance: self.device_instance,
            station_generation: self.station_generation,
            timeout_ms,
            last_received_object_identifier: Some(last.object_identifier),
        };
        plan.validate()
            .map_err(|_| BacnetOwsEventQueryError::InvalidPlan)?;
        Ok(Some(plan))
    }
}

fn json_u64(value: &Value, key: &str) -> Result<u64, BacnetOwsEventQueryError> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(BacnetOwsEventQueryError::InvalidResponse)
}

fn optional_u8(value: &Value, key: &str) -> Result<Option<u8>, BacnetOwsEventQueryError> {
    match value.get(key) {
        Some(Value::Null) | None => Ok(None),
        Some(value) => value
            .as_u64()
            .filter(|value| *value <= u8::MAX as u64)
            .map(|value| Some(value as u8))
            .ok_or(BacnetOwsEventQueryError::InvalidResponse),
    }
}

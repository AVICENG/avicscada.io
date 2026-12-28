//! Niagara bacnetAws-rt device-manager/configuration contracts.
//!
//! This remains a separate BACnet AWS feature family. It ports the typed
//! command surface for object create/delete, DeviceCommunicationControl,
//! ReinitializeDevice and backup/restore jobs. Secrets are referenced by
//! SecretStore handle; plaintext passwords never enter Station artifacts.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetAwsReinitializeCommand {
    ColdStart,
    WarmStart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetAwsCommunicationControl {
    Enable,
    Disable,
    DisableInitiation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetAwsCharacterSet {
    AnsiX34,
    IbmMsKanji,
    JisC6226,
    Ucs4,
    Ucs2,
    Iso8859_1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsDeviceTarget {
    pub device_component_id: String,
    pub device_instance: u32,
    pub network_id: String,
    pub port_id: String,
    pub address: String,
    pub generation: u64,
}

impl BacnetAwsDeviceTarget {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        if self.device_component_id.is_empty()
            || self.device_component_id.len() > 256
            || self.device_instance > 4_194_302
            || self.network_id.is_empty()
            || self.network_id.len() > 128
            || self.port_id.is_empty()
            || self.port_id.len() > 128
            || self.address.is_empty()
            || self.address.len() > 128
            || self.generation == 0
        {
            return Err(BacnetAwsError::InvalidTarget);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsAuthorization {
    pub principal_id: String,
    pub permission: String,
    pub audit_correlation_id: String,
    pub authorized: bool,
    pub generation: u64,
}

impl BacnetAwsAuthorization {
    fn validate(&self, required_permission: &str, generation: u64) -> Result<(), BacnetAwsError> {
        if !self.authorized || self.permission != required_permission {
            return Err(BacnetAwsError::Unauthorized);
        }
        if self.principal_id.is_empty()
            || self.audit_correlation_id.is_empty()
            || self.generation != generation
        {
            return Err(BacnetAwsError::StaleAuthorization);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsReinitializePlan {
    pub target: BacnetAwsDeviceTarget,
    pub command: BacnetAwsReinitializeCommand,
    pub character_set: BacnetAwsCharacterSet,
    pub secret_ref: Option<String>,
    pub authorization: BacnetAwsAuthorization,
}

impl BacnetAwsReinitializePlan {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.target.validate()?;
        if self
            .secret_ref
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 256)
        {
            return Err(BacnetAwsError::InvalidSecretReference);
        }
        self.authorization
            .validate("bacnet.device.reinitialize", self.target.generation)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsCommunicationControlPlan {
    pub target: BacnetAwsDeviceTarget,
    pub command: BacnetAwsCommunicationControl,
    /// BACnet duration is in minutes; zero means indefinite per service semantics.
    pub duration_minutes: u16,
    pub character_set: BacnetAwsCharacterSet,
    pub secret_ref: Option<String>,
    pub authorization: BacnetAwsAuthorization,
}

impl BacnetAwsCommunicationControlPlan {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.target.validate()?;
        if self
            .secret_ref
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 256)
        {
            return Err(BacnetAwsError::InvalidSecretReference);
        }
        self.authorization.validate(
            "bacnet.device.communication_control",
            self.target.generation,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsObjectCreateItem {
    pub object_type: u16,
    pub instance: u32,
    pub object_name: String,
    pub initial_properties: serde_json::Map<String, serde_json::Value>,
}

impl BacnetAwsObjectCreateItem {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        if self.object_type > 1_023
            || self.instance > 4_194_302
            || self.object_name.trim().is_empty()
            || self.object_name.len() > 255
            || self.initial_properties.len() > 256
        {
            return Err(BacnetAwsError::InvalidObjectParameters);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsCreateObjectsPlan {
    pub target: BacnetAwsDeviceTarget,
    pub parent_station_component_id: String,
    pub objects: Vec<BacnetAwsObjectCreateItem>,
    pub send_initial_values: bool,
    pub authorization: BacnetAwsAuthorization,
}

impl BacnetAwsCreateObjectsPlan {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.target.validate()?;
        if self.parent_station_component_id.is_empty()
            || self.parent_station_component_id.len() > 256
            || self.objects.is_empty()
            || self.objects.len() > 512
        {
            return Err(BacnetAwsError::InvalidObjectParameters);
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for object in &self.objects {
            object.validate()?;
            if !ids.insert((object.object_type, object.instance))
                || !names.insert(object.object_name.to_lowercase())
            {
                return Err(BacnetAwsError::DuplicateObject);
            }
        }
        self.authorization
            .validate("bacnet.object.create", self.target.generation)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsObjectDeleteItem {
    pub object_type: u16,
    pub instance: u32,
    pub station_component_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsDeleteObjectsPlan {
    pub target: BacnetAwsDeviceTarget,
    pub objects: Vec<BacnetAwsObjectDeleteItem>,
    pub authorization: BacnetAwsAuthorization,
}

impl BacnetAwsDeleteObjectsPlan {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.target.validate()?;
        if self.objects.is_empty() || self.objects.len() > 512 {
            return Err(BacnetAwsError::InvalidObjectParameters);
        }
        let mut ids = BTreeSet::new();
        for object in &self.objects {
            if object.object_type > 1_023
                || object.instance > 4_194_302
                || object.station_component_id.is_empty()
                || object.station_component_id.len() > 256
                || !ids.insert((object.object_type, object.instance))
            {
                return Err(BacnetAwsError::InvalidObjectParameters);
            }
        }
        self.authorization
            .validate("bacnet.object.delete", self.target.generation)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetAwsTransferPhase {
    Prepared,
    RequestingRemoteFile,
    Transferring,
    Verifying,
    Committing,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsBackupPlan {
    pub target: BacnetAwsDeviceTarget,
    pub device_object_instance: u32,
    pub destination_relative_path: String,
    pub character_set: BacnetAwsCharacterSet,
    pub secret_ref: Option<String>,
    pub authorization: BacnetAwsAuthorization,
    pub generation: u64,
}

impl BacnetAwsBackupPlan {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.target.validate()?;
        validate_relative_path(&self.destination_relative_path)?;
        if self.device_object_instance > 4_194_302 || self.generation != self.target.generation {
            return Err(BacnetAwsError::InvalidTransferPlan);
        }
        if self
            .secret_ref
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 256)
        {
            return Err(BacnetAwsError::InvalidSecretReference);
        }
        self.authorization
            .validate("bacnet.device.backup", self.generation)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsRestorePlan {
    pub target: BacnetAwsDeviceTarget,
    pub device_object_instance: u32,
    pub source_relative_path: String,
    pub character_set: BacnetAwsCharacterSet,
    pub secret_ref: Option<String>,
    pub authorization: BacnetAwsAuthorization,
    pub generation: u64,
}

impl BacnetAwsRestorePlan {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.target.validate()?;
        validate_relative_path(&self.source_relative_path)?;
        if self.device_object_instance > 4_194_302 || self.generation != self.target.generation {
            return Err(BacnetAwsError::InvalidTransferPlan);
        }
        if self
            .secret_ref
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 256)
        {
            return Err(BacnetAwsError::InvalidSecretReference);
        }
        self.authorization
            .validate("bacnet.device.restore", self.generation)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsTransferState {
    pub transfer_id: String,
    pub phase: BacnetAwsTransferPhase,
    pub bytes_transferred: u64,
    pub total_bytes: Option<u64>,
    pub expected_generation: u64,
    pub last_error: Option<String>,
}

impl BacnetAwsTransferState {
    pub fn advance(
        &mut self,
        next: BacnetAwsTransferPhase,
        generation: u64,
    ) -> Result<(), BacnetAwsError> {
        if generation != self.expected_generation {
            return Err(BacnetAwsError::StaleGeneration);
        }
        if matches!(
            self.phase,
            BacnetAwsTransferPhase::Completed
                | BacnetAwsTransferPhase::Failed
                | BacnetAwsTransferPhase::Cancelled
        ) {
            return Err(BacnetAwsError::InvalidTransferTransition);
        }
        let valid = matches!(
            (self.phase, next),
            (
                BacnetAwsTransferPhase::Prepared,
                BacnetAwsTransferPhase::RequestingRemoteFile
            ) | (
                BacnetAwsTransferPhase::RequestingRemoteFile,
                BacnetAwsTransferPhase::Transferring
            ) | (
                BacnetAwsTransferPhase::Transferring,
                BacnetAwsTransferPhase::Transferring
            ) | (
                BacnetAwsTransferPhase::Transferring,
                BacnetAwsTransferPhase::Verifying
            ) | (
                BacnetAwsTransferPhase::Verifying,
                BacnetAwsTransferPhase::Committing
            ) | (
                BacnetAwsTransferPhase::Committing,
                BacnetAwsTransferPhase::Completed
            ) | (_, BacnetAwsTransferPhase::Failed)
                | (_, BacnetAwsTransferPhase::Cancelled)
        );
        if !valid {
            return Err(BacnetAwsError::InvalidTransferTransition);
        }
        self.phase = next;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        if self.transfer_id.is_empty()
            || self.transfer_id.len() > 128
            || self.expected_generation == 0
            || self
                .total_bytes
                .is_some_and(|total| self.bytes_transferred > total)
            || self
                .last_error
                .as_ref()
                .is_some_and(|error| error.is_empty() || error.len() > 512)
            || (self.phase == BacnetAwsTransferPhase::Completed
                && self
                    .total_bytes
                    .is_some_and(|total| total != self.bytes_transferred))
        {
            return Err(BacnetAwsError::InvalidTransferProgress);
        }
        Ok(())
    }

    pub fn record_progress(
        &mut self,
        bytes: u64,
        total: Option<u64>,
    ) -> Result<(), BacnetAwsError> {
        if self.phase != BacnetAwsTransferPhase::Transferring
            || total.is_some_and(|value| bytes > value)
            || bytes < self.bytes_transferred
            || self
                .total_bytes
                .is_some_and(|old| total.is_some_and(|new| old != new))
        {
            return Err(BacnetAwsError::InvalidTransferProgress);
        }
        if self.total_bytes.is_some_and(|known| bytes > known) {
            return Err(BacnetAwsError::InvalidTransferProgress);
        }
        self.bytes_transferred = bytes;
        if total.is_some() {
            self.total_bytes = total;
        }
        Ok(())
    }
}

fn validate_relative_path(path: &str) -> Result<(), BacnetAwsError> {
    if path.is_empty()
        || path.len() > 512
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.contains(':')
        || path
            .split(['/', '\\'])
            .any(|part| part == ".." || part.is_empty())
    {
        return Err(BacnetAwsError::InvalidTransferPath);
    }
    Ok(())
}

/// Niagara AWS object configuration family. Numeric enum values are kept
/// losslessly where Niagara's enum catalogs are device/version dependent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsObjectReference {
    pub object_type: u16,
    pub instance: u32,
}

impl BacnetAwsObjectReference {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        if self.object_type > 1_023 || self.instance > 4_194_302 {
            return Err(BacnetAwsError::InvalidSpecializedObject);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "choice", content = "value", rename_all = "snake_case")]
pub enum BacnetAwsShedLevel {
    Percent(u32),
    Level(u32),
    Amount(f64),
}

impl BacnetAwsShedLevel {
    /// Niagara BBacnetShedLevel CHOICE order: percent=0, level=1, amount=2.
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        match self {
            Self::Percent(value) if *value > 100 => Err(BacnetAwsError::InvalidSpecializedObject),
            Self::Amount(value) if !value.is_finite() => {
                Err(BacnetAwsError::InvalidSpecializedObject)
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsAccumulatorConfig {
    pub object: BacnetAwsObjectReference,
    pub present_value: u32,
    pub scale_choice: u8,
    pub scale: f64,
    pub units: u32,
    pub max_present_value: Option<u32>,
    pub out_of_service: bool,
    pub logging_record: Option<BacnetAwsAccumulatorRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsAccumulatorRecord {
    pub timestamp: String,
    pub present_value: u32,
    pub accumulated_value: u32,
    pub accumulator_status: u32,
}

impl BacnetAwsAccumulatorConfig {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.object.validate()?;
        if self.object.object_type != 23
            || self.scale_choice > 1
            || !self.scale.is_finite()
            || self
                .max_present_value
                .is_some_and(|limit| self.present_value > limit)
            || self
                .logging_record
                .as_ref()
                .is_some_and(|record| record.timestamp.is_empty() || record.timestamp.len() > 64)
        {
            return Err(BacnetAwsError::InvalidSpecializedObject);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsPulseConverterConfig {
    pub object: BacnetAwsObjectReference,
    pub scale_factor: f32,
    pub adjust_value: f32,
    pub count: u32,
    pub update_time: Option<String>,
    pub count_change_time: Option<String>,
    pub count_before_change: Option<u32>,
}

impl BacnetAwsPulseConverterConfig {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.object.validate()?;
        if self.object.object_type != 24
            || !self.scale_factor.is_finite()
            || !self.adjust_value.is_finite()
            || self.update_time.as_ref().is_some_and(|v| v.len() > 64)
            || self
                .count_change_time
                .as_ref()
                .is_some_and(|v| v.len() > 64)
        {
            return Err(BacnetAwsError::InvalidSpecializedObject);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsEventLogConfig {
    pub object: BacnetAwsObjectReference,
    pub enable: bool,
    pub stop_when_full: bool,
    pub buffer_size: u32,
    pub record_count: u32,
    pub total_record_count: u32,
    pub log_buffer_property: u32,
}

impl BacnetAwsEventLogConfig {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.object.validate()?;
        if self.object.object_type != 25
            || self.buffer_size == 0
            || self.record_count > self.buffer_size
            || self.log_buffer_property != 131
        {
            return Err(BacnetAwsError::InvalidSpecializedObject);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsAccessDoorConfig {
    pub object: BacnetAwsObjectReference,
    pub present_value: u32,
    pub status_flags: u8,
    pub event_state: u32,
    pub reliability: u32,
    pub out_of_service: bool,
    pub priority_array: Vec<Option<u32>>,
    pub relinquish_default: u32,
    pub door_pulse_time: u32,
    pub door_extended_pulse_time: u32,
    pub door_open_too_long_time: u32,
}

impl BacnetAwsAccessDoorConfig {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.object.validate()?;
        if self.object.object_type != 30
            || self.status_flags & !0x0f != 0
            || self.priority_array.len() != 16
        {
            return Err(BacnetAwsError::InvalidSpecializedObject);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsLoadControlConfig {
    pub object: BacnetAwsObjectReference,
    pub present_value: u32,
    pub status_flags: u8,
    pub event_state: u32,
    pub requested_shed_level: BacnetAwsShedLevel,
    pub start_time: Option<String>,
    pub shed_duration_minutes: u32,
    pub duty_window_minutes: u32,
    pub enable: bool,
    pub expected_shed_level: BacnetAwsShedLevel,
    pub actual_shed_level: BacnetAwsShedLevel,
    pub shed_levels: Vec<u32>,
    pub shed_level_descriptions: Vec<String>,
}

impl BacnetAwsLoadControlConfig {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.object.validate()?;
        self.requested_shed_level.validate()?;
        self.expected_shed_level.validate()?;
        self.actual_shed_level.validate()?;
        if self.object.object_type != 28
            || self.status_flags & !0x0f != 0
            || self.shed_levels.len() != self.shed_level_descriptions.len()
            || self.shed_levels.len() > 256
            || self.shed_level_descriptions.iter().any(|v| v.len() > 255)
            || self.start_time.as_ref().is_some_and(|v| v.len() > 64)
        {
            return Err(BacnetAwsError::InvalidSpecializedObject);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsCommandAction {
    pub device_identifier: Option<BacnetAwsObjectReference>,
    pub object: BacnetAwsObjectReference,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub priority: Option<u8>,
    pub post_delay_seconds: u32,
    pub quit_on_failure: bool,
    pub write_value: serde_json::Value,
}

impl BacnetAwsCommandAction {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.object.validate()?;
        if let Some(device) = self.device_identifier {
            device.validate()?;
        }
        if self.priority.is_some_and(|v| !(1..=16).contains(&v))
            || self.array_index.is_some_and(|v| v > 4_194_303)
        {
            return Err(BacnetAwsError::InvalidSpecializedObject);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsCommandConfig {
    pub object: BacnetAwsObjectReference,
    pub present_value: u32,
    pub in_process: bool,
    pub all_writes_successful: bool,
    pub action: Vec<BacnetAwsCommandAction>,
}

impl BacnetAwsCommandConfig {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.object.validate()?;
        if self.object.object_type != 0 || self.action.is_empty() || self.action.len() > 256 {
            return Err(BacnetAwsError::InvalidSpecializedObject);
        }
        for action in &self.action {
            action.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsStructuredViewConfig {
    pub object: BacnetAwsObjectReference,
    pub node_type: u32,
    pub subordinate_list: Vec<BacnetAwsObjectReference>,
}

impl BacnetAwsStructuredViewConfig {
    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        self.object.validate()?;
        if self.object.object_type != 29 || self.subordinate_list.len() > 4096 {
            return Err(BacnetAwsError::InvalidSpecializedObject);
        }
        for subordinate in &self.subordinate_list {
            subordinate.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetAwsError {
    InvalidTarget,
    Unauthorized,
    StaleAuthorization,
    StaleGeneration,
    InvalidSecretReference,
    InvalidObjectParameters,
    DuplicateObject,
    InvalidTransferPlan,
    InvalidTransferPath,
    InvalidTransferTransition,
    InvalidTransferProgress,
    TransferChunkOutOfOrder,
    ConflictingTransferChunk,
    TransferChecksumMismatch,
    TransferChunkCapacityExceeded,
    InvalidSpecializedObject,
}

#[cfg(test)]
mod specialized_object_tests {
    use super::*;

    #[test]
    fn specialized_object_ids_match_niagara_aws_family() {
        let accumulator = BacnetAwsAccumulatorConfig {
            object: BacnetAwsObjectReference {
                object_type: 23,
                instance: 1,
            },
            present_value: 10,
            scale_choice: 0,
            scale: 1.0,
            units: 95,
            max_present_value: Some(100),
            out_of_service: false,
            logging_record: None,
        };
        assert!(accumulator.validate().is_ok());

        let pulse = BacnetAwsPulseConverterConfig {
            object: BacnetAwsObjectReference {
                object_type: 24,
                instance: 2,
            },
            scale_factor: 1.0,
            adjust_value: 0.0,
            count: 42,
            update_time: None,
            count_change_time: None,
            count_before_change: None,
        };
        assert!(pulse.validate().is_ok());

        let event_log = BacnetAwsEventLogConfig {
            object: BacnetAwsObjectReference {
                object_type: 25,
                instance: 3,
            },
            enable: true,
            stop_when_full: false,
            buffer_size: 100,
            record_count: 4,
            total_record_count: 10,
            log_buffer_property: 131,
        };
        assert!(event_log.validate().is_ok());
    }

    #[test]
    fn shed_level_choice_validation_is_fail_closed() {
        assert!(BacnetAwsShedLevel::Percent(100).validate().is_ok());
        assert!(BacnetAwsShedLevel::Percent(101).validate().is_err());
        assert!(BacnetAwsShedLevel::Amount(f64::NAN).validate().is_err());
    }

    #[test]
    fn access_door_requires_exact_priority_array_shape() {
        let door = BacnetAwsAccessDoorConfig {
            object: BacnetAwsObjectReference {
                object_type: 30,
                instance: 4,
            },
            present_value: 0,
            status_flags: 0,
            event_state: 0,
            reliability: 0,
            out_of_service: false,
            priority_array: vec![None; 16],
            relinquish_default: 0,
            door_pulse_time: 1,
            door_extended_pulse_time: 2,
            door_open_too_long_time: 3,
        };
        assert!(door.validate().is_ok());
        let mut invalid = door;
        invalid.priority_array.pop();
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn command_actions_and_structured_view_validate_references() {
        let action = BacnetAwsCommandAction {
            device_identifier: None,
            object: BacnetAwsObjectReference {
                object_type: 2,
                instance: 8,
            },
            property_id: 85,
            array_index: None,
            priority: Some(8),
            post_delay_seconds: 0,
            quit_on_failure: true,
            write_value: serde_json::json!({"kind":"real","value":21.5}),
        };
        let command = BacnetAwsCommandConfig {
            object: BacnetAwsObjectReference {
                object_type: 0,
                instance: 9,
            },
            present_value: 1,
            in_process: false,
            all_writes_successful: true,
            action: vec![action],
        };
        assert!(command.validate().is_ok());

        let view = BacnetAwsStructuredViewConfig {
            object: BacnetAwsObjectReference {
                object_type: 29,
                instance: 10,
            },
            node_type: 0,
            subordinate_list: vec![BacnetAwsObjectReference {
                object_type: 2,
                instance: 8,
            }],
        };
        assert!(view.validate().is_ok());
    }
}

/// Durable Station-side ledger for Niagara AWS backup/restore byte streams.
/// The C Worker transports chunks only; Station verifies the complete digest
/// and owns the final filesystem transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetAwsDurableTransferPhase {
    Prepared,
    Transferring,
    Verifying,
    ReadyToCommit,
    Committed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsTransferChunk {
    pub offset: u64,
    pub byte_length: u32,
    /// SHA-256 of this exact chunk, computed by the trusted Station host.
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsTransferLedger {
    pub transfer_id: String,
    pub generation: u64,
    pub phase: BacnetAwsDurableTransferPhase,
    pub expected_total_bytes: u64,
    pub expected_sha256: String,
    pub next_offset: u64,
    pub chunks: std::collections::BTreeMap<u64, BacnetAwsTransferChunk>,
    pub failure: Option<String>,
}

impl BacnetAwsTransferLedger {
    pub fn new(
        transfer_id: impl Into<String>,
        generation: u64,
        expected_total_bytes: u64,
        expected_sha256: impl Into<String>,
    ) -> Result<Self, BacnetAwsError> {
        let transfer_id = transfer_id.into();
        let expected_sha256 = expected_sha256.into();
        if transfer_id.is_empty()
            || transfer_id.len() > 128
            || generation == 0
            || expected_total_bytes == 0
            || expected_total_bytes > 1_073_741_824
            || !valid_sha256(&expected_sha256)
        {
            return Err(BacnetAwsError::InvalidTransferPlan);
        }
        Ok(Self {
            transfer_id,
            generation,
            phase: BacnetAwsDurableTransferPhase::Prepared,
            expected_total_bytes,
            expected_sha256: expected_sha256.to_ascii_lowercase(),
            next_offset: 0,
            chunks: std::collections::BTreeMap::new(),
            failure: None,
        })
    }

    pub fn begin(&mut self, active_generation: u64) -> Result<(), BacnetAwsError> {
        self.check_generation(active_generation)?;
        if self.phase != BacnetAwsDurableTransferPhase::Prepared {
            return Err(BacnetAwsError::InvalidTransferTransition);
        }
        self.phase = BacnetAwsDurableTransferPhase::Transferring;
        Ok(())
    }

    /// Accept strictly sequential chunks. A byte-identical replay is
    /// idempotent; overlapping, skipped or conflicting chunks are rejected.
    pub fn record_chunk(
        &mut self,
        active_generation: u64,
        chunk: BacnetAwsTransferChunk,
    ) -> Result<bool, BacnetAwsError> {
        self.check_generation(active_generation)?;
        if self.phase != BacnetAwsDurableTransferPhase::Transferring
            || chunk.byte_length == 0
            || chunk.byte_length > 65_536
            || !valid_sha256(&chunk.sha256)
        {
            return Err(BacnetAwsError::InvalidTransferProgress);
        }
        if chunk.offset < self.next_offset {
            return match self.chunks.get(&chunk.offset) {
                Some(existing) if existing == &chunk => Ok(false),
                _ => Err(BacnetAwsError::ConflictingTransferChunk),
            };
        }
        if chunk.offset != self.next_offset {
            return Err(BacnetAwsError::TransferChunkOutOfOrder);
        }
        if self.chunks.len() >= 16_384 {
            return Err(BacnetAwsError::TransferChunkCapacityExceeded);
        }
        let next = self
            .next_offset
            .checked_add(u64::from(chunk.byte_length))
            .filter(|value| *value <= self.expected_total_bytes)
            .ok_or(BacnetAwsError::InvalidTransferProgress)?;
        self.chunks.insert(chunk.offset, chunk);
        self.next_offset = next;
        Ok(true)
    }

    pub fn begin_verification(&mut self, active_generation: u64) -> Result<(), BacnetAwsError> {
        self.check_generation(active_generation)?;
        if self.phase != BacnetAwsDurableTransferPhase::Transferring
            || self.next_offset != self.expected_total_bytes
        {
            return Err(BacnetAwsError::InvalidTransferProgress);
        }
        self.phase = BacnetAwsDurableTransferPhase::Verifying;
        Ok(())
    }

    /// The trusted Station host computes the digest over the assembled file.
    /// A mismatch is terminal and never reaches the commit phase.
    pub fn confirm_checksum(
        &mut self,
        active_generation: u64,
        actual_sha256: &str,
    ) -> Result<(), BacnetAwsError> {
        self.check_generation(active_generation)?;
        if self.phase != BacnetAwsDurableTransferPhase::Verifying || !valid_sha256(actual_sha256) {
            return Err(BacnetAwsError::InvalidTransferTransition);
        }
        if !self.expected_sha256.eq_ignore_ascii_case(actual_sha256) {
            self.phase = BacnetAwsDurableTransferPhase::Failed;
            self.failure = Some("sha256_mismatch".into());
            return Err(BacnetAwsError::TransferChecksumMismatch);
        }
        self.phase = BacnetAwsDurableTransferPhase::ReadyToCommit;
        Ok(())
    }

    /// Call only after the Station's atomic file replacement/commit succeeds.
    pub fn confirm_commit(&mut self, active_generation: u64) -> Result<(), BacnetAwsError> {
        self.check_generation(active_generation)?;
        if self.phase != BacnetAwsDurableTransferPhase::ReadyToCommit {
            return Err(BacnetAwsError::InvalidTransferTransition);
        }
        self.phase = BacnetAwsDurableTransferPhase::Committed;
        Ok(())
    }

    pub fn fail(&mut self, active_generation: u64, reason: &str) -> Result<(), BacnetAwsError> {
        self.check_generation(active_generation)?;
        if matches!(
            self.phase,
            BacnetAwsDurableTransferPhase::Committed
                | BacnetAwsDurableTransferPhase::Failed
                | BacnetAwsDurableTransferPhase::Cancelled
        ) || reason.trim().is_empty()
            || reason.len() > 512
        {
            return Err(BacnetAwsError::InvalidTransferTransition);
        }
        self.failure = Some(reason.to_owned());
        self.phase = BacnetAwsDurableTransferPhase::Failed;
        Ok(())
    }

    pub fn cancel(&mut self, active_generation: u64) -> Result<(), BacnetAwsError> {
        self.check_generation(active_generation)?;
        if matches!(
            self.phase,
            BacnetAwsDurableTransferPhase::Committed
                | BacnetAwsDurableTransferPhase::Failed
                | BacnetAwsDurableTransferPhase::Cancelled
        ) {
            return Err(BacnetAwsError::InvalidTransferTransition);
        }
        self.phase = BacnetAwsDurableTransferPhase::Cancelled;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), BacnetAwsError> {
        if self.transfer_id.is_empty()
            || self.transfer_id.len() > 128
            || self.generation == 0
            || !valid_sha256(&self.expected_sha256)
            || self.expected_total_bytes == 0
            || self.expected_total_bytes > 1_073_741_824
            || self.next_offset > self.expected_total_bytes
            || self.chunks.len() > 16_384
        {
            return Err(BacnetAwsError::InvalidTransferProgress);
        }
        let mut offset = 0_u64;
        for (key, chunk) in &self.chunks {
            if *key != offset
                || chunk.offset != offset
                || chunk.byte_length == 0
                || chunk.byte_length > 65_536
                || !valid_sha256(&chunk.sha256)
            {
                return Err(BacnetAwsError::InvalidTransferProgress);
            }
            offset = offset
                .checked_add(u64::from(chunk.byte_length))
                .ok_or(BacnetAwsError::InvalidTransferProgress)?;
        }
        if offset != self.next_offset
            || (matches!(
                self.phase,
                BacnetAwsDurableTransferPhase::Verifying
                    | BacnetAwsDurableTransferPhase::ReadyToCommit
                    | BacnetAwsDurableTransferPhase::Committed
            ) && offset != self.expected_total_bytes)
        {
            return Err(BacnetAwsError::InvalidTransferProgress);
        }
        Ok(())
    }

    fn check_generation(&self, active_generation: u64) -> Result<(), BacnetAwsError> {
        if self.generation != active_generation {
            Err(BacnetAwsError::StaleGeneration)
        } else {
            Ok(())
        }
    }
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

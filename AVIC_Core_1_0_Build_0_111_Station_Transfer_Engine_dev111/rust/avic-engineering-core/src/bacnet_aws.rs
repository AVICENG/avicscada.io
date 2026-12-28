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
        if self.device_component_id.is_empty() || self.device_component_id.len() > 256
            || self.device_instance > 4_194_302
            || self.network_id.is_empty() || self.network_id.len() > 128
            || self.port_id.is_empty() || self.port_id.len() > 128
            || self.address.is_empty() || self.address.len() > 128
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
        if self.principal_id.is_empty() || self.audit_correlation_id.is_empty()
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
        if self.secret_ref.as_ref().is_some_and(|s| s.is_empty() || s.len() > 256) {
            return Err(BacnetAwsError::InvalidSecretReference);
        }
        self.authorization.validate("bacnet.device.reinitialize", self.target.generation)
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
        if self.secret_ref.as_ref().is_some_and(|s| s.is_empty() || s.len() > 256) {
            return Err(BacnetAwsError::InvalidSecretReference);
        }
        self.authorization.validate("bacnet.device.communication_control", self.target.generation)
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
        if self.object_type > 1_023 || self.instance > 4_194_302
            || self.object_name.trim().is_empty() || self.object_name.len() > 255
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
        if self.parent_station_component_id.is_empty() || self.parent_station_component_id.len() > 256
            || self.objects.is_empty() || self.objects.len() > 512
        {
            return Err(BacnetAwsError::InvalidObjectParameters);
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for object in &self.objects {
            object.validate()?;
            if !ids.insert((object.object_type, object.instance)) || !names.insert(object.object_name.to_lowercase()) {
                return Err(BacnetAwsError::DuplicateObject);
            }
        }
        self.authorization.validate("bacnet.object.create", self.target.generation)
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
            if object.object_type > 1_023 || object.instance > 4_194_302
                || object.station_component_id.is_empty() || object.station_component_id.len() > 256
                || !ids.insert((object.object_type, object.instance))
            {
                return Err(BacnetAwsError::InvalidObjectParameters);
            }
        }
        self.authorization.validate("bacnet.object.delete", self.target.generation)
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
        if self.secret_ref.as_ref().is_some_and(|s| s.is_empty() || s.len() > 256) {
            return Err(BacnetAwsError::InvalidSecretReference);
        }
        self.authorization.validate("bacnet.device.backup", self.generation)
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
        if self.secret_ref.as_ref().is_some_and(|s| s.is_empty() || s.len() > 256) {
            return Err(BacnetAwsError::InvalidSecretReference);
        }
        self.authorization.validate("bacnet.device.restore", self.generation)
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
    pub fn advance(&mut self, next: BacnetAwsTransferPhase, generation: u64) -> Result<(), BacnetAwsError> {
        if generation != self.expected_generation {
            return Err(BacnetAwsError::StaleGeneration);
        }
        let valid = matches!(
            (self.phase, next),
            (BacnetAwsTransferPhase::Prepared, BacnetAwsTransferPhase::RequestingRemoteFile)
                | (BacnetAwsTransferPhase::RequestingRemoteFile, BacnetAwsTransferPhase::Transferring)
                | (BacnetAwsTransferPhase::Transferring, BacnetAwsTransferPhase::Transferring)
                | (BacnetAwsTransferPhase::Transferring, BacnetAwsTransferPhase::Verifying)
                | (BacnetAwsTransferPhase::Verifying, BacnetAwsTransferPhase::Committing)
                | (BacnetAwsTransferPhase::Committing, BacnetAwsTransferPhase::Completed)
                | (_, BacnetAwsTransferPhase::Failed)
                | (_, BacnetAwsTransferPhase::Cancelled)
        );
        if !valid { return Err(BacnetAwsError::InvalidTransferTransition); }
        self.phase = next;
        Ok(())
    }

    pub fn record_progress(&mut self, bytes: u64, total: Option<u64>) -> Result<(), BacnetAwsError> {
        if self.phase != BacnetAwsTransferPhase::Transferring
            || total.is_some_and(|value| bytes > value)
            || self.total_bytes.is_some_and(|old| total.is_some_and(|new| old != new))
        {
            return Err(BacnetAwsError::InvalidTransferProgress);
        }
        self.bytes_transferred = bytes;
        if total.is_some() { self.total_bytes = total; }
        Ok(())
    }
}

fn validate_relative_path(path: &str) -> Result<(), BacnetAwsError> {
    if path.is_empty() || path.len() > 512 || path.starts_with('/')
        || path.starts_with('\\') || path.contains(':')
        || path.split(['/', '\\']).any(|part| part == ".." || part.is_empty())
    {
        return Err(BacnetAwsError::InvalidTransferPath);
    }
    Ok(())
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
}

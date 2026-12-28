//! Rust-owned BACnet Device Manager jobs declared by Niagara bacnet-rt/bacnet-wb.
//! These are Station command intents. The C BACnet worker performs only the
//! corresponding confirmed/unconfirmed service encoding and transport.
use serde::{Deserialize, Serialize};

pub const BACNET_MAX_DEVICE_INSTANCE: u32 = 4_194_302;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetTimeSyncMode { Utc, Local }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWhoHasConfig {
    pub low_device_instance: Option<u32>,
    pub high_device_instance: Option<u32>,
    pub object_type: Option<u16>,
    pub object_instance: Option<u32>,
    pub network_scope: Option<String>,
}

impl BacnetWhoHasConfig {
    pub fn validate(&self) -> Result<(), BacnetManagementJobError> {
        if let (Some(low), Some(high)) = (self.low_device_instance, self.high_device_instance) {
            if low > high || high > BACNET_MAX_DEVICE_INSTANCE {
                return Err(BacnetManagementJobError::InvalidInstanceRange);
            }
        }
        if self.low_device_instance.is_some_and(|value| value > BACNET_MAX_DEVICE_INSTANCE)
            || self.high_device_instance.is_some_and(|value| value > BACNET_MAX_DEVICE_INSTANCE)
            || self.object_instance.is_some_and(|value| value > BACNET_MAX_DEVICE_INSTANCE)
            || self.object_type.is_some_and(|value| value >= 64)
        {
            return Err(BacnetManagementJobError::InvalidObjectIdentity);
        }
        if self.object_type.is_some() != self.object_instance.is_some() {
            return Err(BacnetManagementJobError::IncompleteObjectIdentity);
        }
        if self.network_scope.as_ref().is_some_and(|scope| scope.trim().is_empty()) {
            return Err(BacnetManagementJobError::InvalidNetworkScope);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTimeSyncConfig {
    pub mode: BacnetTimeSyncMode,
    pub target_device_instance: Option<u32>,
    pub timestamp_unix_millis: i64,
    /// Must be granted by Station RBAC; never inferred from device/network role.
    pub time_synchronization_permission: bool,
}

impl BacnetTimeSyncConfig {
    pub fn validate(&self) -> Result<(), BacnetManagementJobError> {
        if self.target_device_instance.is_some_and(|id| id > BACNET_MAX_DEVICE_INSTANCE) {
            return Err(BacnetManagementJobError::InvalidObjectIdentity);
        }
        if !self.time_synchronization_permission {
            return Err(BacnetManagementJobError::TimeSynchronizationPermissionRequired);
        }
        if self.timestamp_unix_millis < 0 {
            return Err(BacnetManagementJobError::InvalidTimestamp);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetChangeDeviceIdConfig {
    pub device_object_instance: u32,
    pub expected_current_device_instance: u32,
    pub new_device_instance: u32,
    /// Device ID changes are disruptive and require explicit operator intent.
    pub operator_confirmed: bool,
}

impl BacnetChangeDeviceIdConfig {
    pub fn validate(&self) -> Result<(), BacnetManagementJobError> {
        if self.device_object_instance > BACNET_MAX_DEVICE_INSTANCE
            || self.expected_current_device_instance > BACNET_MAX_DEVICE_INSTANCE
            || self.new_device_instance > BACNET_MAX_DEVICE_INSTANCE
        {
            return Err(BacnetManagementJobError::InvalidObjectIdentity);
        }
        if self.device_object_instance != self.expected_current_device_instance {
            return Err(BacnetManagementJobError::CurrentDeviceIdentityMismatch);
        }
        if self.expected_current_device_instance == self.new_device_instance {
            return Err(BacnetManagementJobError::DeviceIdUnchanged);
        }
        if !self.operator_confirmed {
            return Err(BacnetManagementJobError::OperatorConfirmationRequired);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "job", content = "config", rename_all = "snake_case")]
pub enum BacnetDeviceManagerJob {
    WhoHas(BacnetWhoHasConfig),
    TimeSynchronization(BacnetTimeSyncConfig),
    ChangeDeviceId(BacnetChangeDeviceIdConfig),
}

impl BacnetDeviceManagerJob {
    pub fn validate(&self) -> Result<(), BacnetManagementJobError> {
        match self {
            Self::WhoHas(config) => config.validate(),
            Self::TimeSynchronization(config) => config.validate(),
            Self::ChangeDeviceId(config) => config.validate(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetManagementJobError {
    InvalidInstanceRange,
    InvalidObjectIdentity,
    IncompleteObjectIdentity,
    InvalidNetworkScope,
    TimeSynchronizationPermissionRequired,
    InvalidTimestamp,
    CurrentDeviceIdentityMismatch,
    DeviceIdUnchanged,
    OperatorConfirmationRequired,
}

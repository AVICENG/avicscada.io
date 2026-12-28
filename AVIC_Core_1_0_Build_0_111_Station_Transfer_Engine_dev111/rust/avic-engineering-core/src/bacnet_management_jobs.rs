//! Rust-owned BACnet Device Manager jobs declared by Niagara bacnet-rt/bacnet-wb.
//! These are Station command intents. The C BACnet worker performs only the
//! corresponding confirmed/unconfirmed service encoding and transport.
use serde::{Deserialize, Serialize};

pub const BACNET_MAX_DEVICE_INSTANCE: u32 = 4_194_302;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetTimeSyncMode {
    Utc,
    Local,
}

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
        if self
            .low_device_instance
            .is_some_and(|value| value > BACNET_MAX_DEVICE_INSTANCE)
            || self
                .high_device_instance
                .is_some_and(|value| value > BACNET_MAX_DEVICE_INSTANCE)
            || self
                .object_instance
                .is_some_and(|value| value > BACNET_MAX_DEVICE_INSTANCE)
            || self.object_type.is_some_and(|value| value >= 64)
        {
            return Err(BacnetManagementJobError::InvalidObjectIdentity);
        }
        if self.object_type.is_some() != self.object_instance.is_some() {
            return Err(BacnetManagementJobError::IncompleteObjectIdentity);
        }
        if self
            .network_scope
            .as_ref()
            .is_some_and(|scope| scope.trim().is_empty())
        {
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
        if self
            .target_device_instance
            .is_some_and(|id| id > BACNET_MAX_DEVICE_INSTANCE)
        {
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
    InvalidWhoHasResponse,
    InvalidJobId,
    WrongJobPhase,
    ResponseLimitReached,
}

/// Runtime state of Niagara's asynchronous Who-Has manager job.
/// Responses are observations: duplicates are retained because multiple
/// devices may legitimately answer the same object query.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetWhoHasPhase {
    Collecting,
    Completed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetLinkLayer {
    Ip,
    Ethernet,
    Mstp,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWhoHasResponse {
    pub device_instance: u32,
    pub object_type: u16,
    pub object_instance: u32,
    pub source_address: String,
    pub network_scope: Option<String>,
    pub link_layer: BacnetLinkLayer,
}

impl BacnetWhoHasResponse {
    pub fn validate(&self) -> Result<(), BacnetManagementJobError> {
        if self.device_instance > BACNET_MAX_DEVICE_INSTANCE
            || self.object_instance > BACNET_MAX_DEVICE_INSTANCE
            || self.object_type >= 64
            || self.source_address.trim().is_empty()
            || self.source_address.len() > 256
            || self
                .network_scope
                .as_ref()
                .is_some_and(|s| s.trim().is_empty() || s.len() > 128)
        {
            return Err(BacnetManagementJobError::InvalidWhoHasResponse);
        }
        Ok(())
    }
}

pub const BACNET_WHO_HAS_MAX_RESPONSES: usize = 4_096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWhoHasJob {
    pub job_id: String,
    pub config: BacnetWhoHasConfig,
    pub phase: BacnetWhoHasPhase,
    pub responses: Vec<BacnetWhoHasResponse>,
    pub rejected_responses: u64,
}

impl BacnetWhoHasJob {
    pub fn new(
        job_id: impl Into<String>,
        config: BacnetWhoHasConfig,
    ) -> Result<Self, BacnetManagementJobError> {
        config.validate()?;
        let job_id = job_id.into();
        if !valid_management_job_id(&job_id) {
            return Err(BacnetManagementJobError::InvalidJobId);
        }
        Ok(Self {
            job_id,
            config,
            phase: BacnetWhoHasPhase::Collecting,
            responses: Vec::new(),
            rejected_responses: 0,
        })
    }

    /// Apply Niagara's Who-Has object and device-instance filters. Out-of-scope
    /// replies are counted and ignored; duplicate matching replies are retained.
    pub fn record_response(
        &mut self,
        response: BacnetWhoHasResponse,
    ) -> Result<bool, BacnetManagementJobError> {
        if self.phase != BacnetWhoHasPhase::Collecting {
            return Err(BacnetManagementJobError::WrongJobPhase);
        }
        response.validate()?;
        let in_range = self
            .config
            .low_device_instance
            .map_or(true, |low| response.device_instance >= low)
            && self
                .config
                .high_device_instance
                .map_or(true, |high| response.device_instance <= high);
        let object_matches = self
            .config
            .object_type
            .map_or(true, |kind| response.object_type == kind)
            && self
                .config
                .object_instance
                .map_or(true, |instance| response.object_instance == instance);
        let network_matches = self
            .config
            .network_scope
            .as_ref()
            .map_or(true, |scope| response.network_scope.as_ref() == Some(scope));
        if !in_range || !object_matches || !network_matches {
            self.rejected_responses = self.rejected_responses.saturating_add(1);
            return Ok(false);
        }
        if self.responses.len() >= BACNET_WHO_HAS_MAX_RESPONSES {
            return Err(BacnetManagementJobError::ResponseLimitReached);
        }
        self.responses.push(response);
        Ok(true)
    }

    /// Complete only after the configured response window expires.
    pub fn complete(&mut self) -> Result<(), BacnetManagementJobError> {
        if self.phase != BacnetWhoHasPhase::Collecting {
            return Err(BacnetManagementJobError::WrongJobPhase);
        }
        self.phase = BacnetWhoHasPhase::Completed;
        Ok(())
    }

    pub fn cancel(&mut self) -> Result<(), BacnetManagementJobError> {
        if self.phase != BacnetWhoHasPhase::Collecting {
            return Err(BacnetManagementJobError::WrongJobPhase);
        }
        self.phase = BacnetWhoHasPhase::Cancelled;
        Ok(())
    }
}

/// TimeSynchronization and UTCTimeSynchronization are unconfirmed services.
/// A successful Worker send is recorded as Sent, never as a remote ACK.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetTimeSyncJobPhase {
    AwaitingConfirmation,
    ReadyToDispatch,
    Sent,
    SendFailed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTimeSyncJob {
    pub job_id: String,
    pub config: BacnetTimeSyncConfig,
    pub phase: BacnetTimeSyncJobPhase,
    pub failure_code: Option<String>,
}

impl BacnetTimeSyncJob {
    pub fn new(
        job_id: impl Into<String>,
        config: BacnetTimeSyncConfig,
    ) -> Result<Self, BacnetManagementJobError> {
        config.validate()?;
        let job_id = job_id.into();
        if !valid_management_job_id(&job_id) {
            return Err(BacnetManagementJobError::InvalidJobId);
        }
        Ok(Self {
            job_id,
            config,
            phase: BacnetTimeSyncJobPhase::AwaitingConfirmation,
            failure_code: None,
        })
    }

    /// Operator confirmation is independent of Station RBAC; both gates apply.
    pub fn confirm(&mut self, operator_confirmed: bool) -> Result<(), BacnetManagementJobError> {
        if self.phase != BacnetTimeSyncJobPhase::AwaitingConfirmation {
            return Err(BacnetManagementJobError::WrongJobPhase);
        }
        if !operator_confirmed {
            return Err(BacnetManagementJobError::OperatorConfirmationRequired);
        }
        self.phase = BacnetTimeSyncJobPhase::ReadyToDispatch;
        Ok(())
    }

    /// Success means the Worker emitted the unconfirmed request on the link;
    /// it does not imply remote acknowledgement or property readback.
    pub fn record_send_result(
        &mut self,
        send_succeeded: bool,
    ) -> Result<(), BacnetManagementJobError> {
        if self.phase != BacnetTimeSyncJobPhase::ReadyToDispatch {
            return Err(BacnetManagementJobError::WrongJobPhase);
        }
        if send_succeeded {
            self.phase = BacnetTimeSyncJobPhase::Sent;
        } else {
            self.phase = BacnetTimeSyncJobPhase::SendFailed;
            self.failure_code = Some("worker_send_failed".into());
        }
        Ok(())
    }

    pub fn cancel(&mut self) -> Result<(), BacnetManagementJobError> {
        if !matches!(
            self.phase,
            BacnetTimeSyncJobPhase::AwaitingConfirmation | BacnetTimeSyncJobPhase::ReadyToDispatch
        ) {
            return Err(BacnetManagementJobError::WrongJobPhase);
        }
        self.phase = BacnetTimeSyncJobPhase::Cancelled;
        Ok(())
    }
}

fn valid_management_job_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:. ".contains(&b))
}

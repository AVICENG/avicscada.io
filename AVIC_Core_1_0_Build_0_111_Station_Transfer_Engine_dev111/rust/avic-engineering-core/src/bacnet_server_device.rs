//! Niagara-derived BACnet DeviceHandler service state owned by Engineering Core.
//!
//! The C Worker decodes/encodes BACnet service APDUs. It must not make
//! authorization, communication-control, restart, backup or restore decisions.
//! The caller supplies the authenticated Station principal and current Station
//! generation from trusted runtime state; neither is accepted from the APDU.
//!
//! This module models DeviceCommunicationControl (DCC) and ReinitializeDevice
//! as explicit, auditable transitions. Backup/restore is deliberately a
//! multi-step session, not a one-shot file operation. Physical reset and file
//! transfer are emitted as intents for the Station/Worker orchestration layer.

use crate::bacnet_server_contract::BacnetObjectId;
use serde::{Deserialize, Serialize};

pub const BACNET_DEVICE_REASON_MAX_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDeviceCommunicationMode {
    Enable,
    Disable,
    DisableInitiation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceCommunicationControlRequest {
    pub mode: BacnetDeviceCommunicationMode,
    /// BACnet duration is expressed in minutes. None means no automatic
    /// re-enable; this requires the caller's explicit indefinite-control grant.
    pub duration_minutes: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDeviceCommunicationState {
    #[default]
    Enabled,
    Disabled {
        until_unix_ms: Option<u64>,
    },
    DisableInitiation {
        until_unix_ms: Option<u64>,
    },
}

impl BacnetDeviceCommunicationState {
    pub fn permits_initiation(&self) -> bool {
        matches!(self, Self::Enabled)
    }

    pub fn permits_communication(&self) -> bool {
        !matches!(self, Self::Disabled { .. })
    }

    fn expire(&mut self, now_unix_ms: u64) -> bool {
        let expired = match self {
            Self::Disabled { until_unix_ms } | Self::DisableInitiation { until_unix_ms } => {
                until_unix_ms.is_some_and(|deadline| now_unix_ms >= deadline)
            }
            Self::Enabled => false,
        };
        if expired {
            *self = Self::Enabled;
        }
        expired
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u32)]
pub enum BacnetReinitializeOperation {
    ColdStart = 0,
    WarmStart = 1,
    StartBackup = 2,
    EndBackup = 3,
    StartRestore = 4,
    EndRestore = 5,
    AbortRestore = 6,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "phase")]
pub enum BacnetBackupRestorePhase {
    #[default]
    Idle,
    BackupStarted {
        principal_id: String,
        peer_id: String,
        generation: u64,
    },
    RestoreStarted {
        principal_id: String,
        peer_id: String,
        generation: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum BacnetDeviceIntent {
    None,
    BeginBackup,
    FinishBackup,
    BeginRestore,
    FinishRestore,
    AbortRestore,
    ColdRestart,
    WarmRestart,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceAuditEvent {
    pub generation: u64,
    pub principal_id: String,
    pub peer_id: String,
    pub operation: String,
    pub outcome: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceHandlerState {
    pub generation: u64,
    pub communication: BacnetDeviceCommunicationState,
    pub backup_restore: BacnetBackupRestorePhase,
    /// Niagara DeviceHandler backupFileId; only this configured File object
    /// updates lastBackupCommunicationTime while backup/restore is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_file_id: Option<BacnetObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_backup_communication_unix_ms: Option<u64>,
    /// A reset intent is recorded but never executed by this state machine.
    pub pending_restart: Option<BacnetReinitializeOperation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetDeviceRequestContext<'a> {
    pub generation: u64,
    pub principal_id: &'a str,
    pub peer_id: &'a str,
}

impl BacnetDeviceHandlerState {
    pub fn new(generation: u64) -> Self {
        Self {
            generation,
            communication: BacnetDeviceCommunicationState::Enabled,
            backup_restore: BacnetBackupRestorePhase::Idle,
            backup_file_id: None,
            last_backup_communication_unix_ms: None,
            pending_restart: None,
        }
    }

    /// A new Station generation fences all old backup/restore sessions and
    /// clears stale communication-control deadlines. The caller persists this
    /// transition before activating the replacement generation.
    pub fn activate_generation(&mut self, generation: u64) -> Result<(), BacnetDeviceHandlerError> {
        if generation <= self.generation {
            return Err(BacnetDeviceHandlerError::StaleGeneration);
        }
        self.generation = generation;
        self.communication = BacnetDeviceCommunicationState::Enabled;
        self.backup_restore = BacnetBackupRestorePhase::Idle;
        self.backup_file_id = None;
        self.last_backup_communication_unix_ms = None;
        self.pending_restart = None;
        Ok(())
    }

    pub fn set_backup_file_id(&mut self, file_id: Option<BacnetObjectId>) -> bool {
        if file_id.is_some_and(|object| object.object_type != 10) {
            return false;
        }
        self.backup_file_id = file_id;
        true
    }

    pub fn last_backup_communication_unix_ms(&self) -> Option<u64> {
        self.last_backup_communication_unix_ms
    }

    /// Niagara FileHandler updates this timestamp only when the configured
    /// backup File object is accessed during an active backup/restore session.
    pub fn note_backup_file_communication(
        &mut self,
        file_id: BacnetObjectId,
        now_unix_ms: u64,
    ) -> bool {
        if file_id.object_type == 10
            && self.backup_file_id == Some(file_id)
            && self.backup_restore != BacnetBackupRestorePhase::Idle
        {
            self.last_backup_communication_unix_ms = Some(now_unix_ms);
            true
        } else {
            false
        }
    }

    pub fn expire_communication_control(&mut self, now_unix_ms: u64) -> bool {
        self.communication.expire(now_unix_ms)
    }

    pub fn apply_communication_control<Authorize, Audit>(
        &mut self,
        context: BacnetDeviceRequestContext<'_>,
        request: BacnetDeviceCommunicationControlRequest,
        now_unix_ms: u64,
        mut authorize: Authorize,
        mut audit: Audit,
    ) -> Result<(), BacnetDeviceHandlerError>
    where
        Authorize: FnMut(&BacnetDeviceAuthorization) -> Result<(), String>,
        Audit: FnMut(&BacnetDeviceAuditEvent) -> Result<(), String>,
    {
        let BacnetDeviceRequestContext {
            generation,
            principal_id,
            peer_id,
        } = context;
        self.check_generation(generation)?;
        validate_identity(principal_id, peer_id)?;
        // Niagara distinguishes an omitted duration from a supplied zero
        // duration, but both are indefinite. A positive duration schedules
        // re-enable; Enable always cancels the existing ticket.
        let indefinite = request.mode != BacnetDeviceCommunicationMode::Enable
            && request
                .duration_minutes
                .is_none_or(|duration| duration == 0);
        let authorization = BacnetDeviceAuthorization {
            generation,
            principal_id: principal_id.to_owned(),
            peer_id: peer_id.to_owned(),
            operation: match request.mode {
                BacnetDeviceCommunicationMode::Enable => "device_communication_enable",
                BacnetDeviceCommunicationMode::Disable => "device_communication_disable",
                BacnetDeviceCommunicationMode::DisableInitiation => {
                    "device_communication_disable_initiation"
                }
            }
            .to_owned(),
            requires_indefinite_grant: indefinite,
            requires_export_license: false,
            requires_reinitialize_allowed: false,
            requires_communication_enabled: false,
            requires_operational_device: false,
        };
        if let Err(reason) = authorize(&authorization) {
            let event = BacnetDeviceAuditEvent {
                generation,
                principal_id: principal_id.to_owned(),
                peer_id: peer_id.to_owned(),
                operation: authorization.operation.clone(),
                outcome: "denied".to_owned(),
                reason: reason.clone(),
            };
            audit(&event).map_err(BacnetDeviceHandlerError::AuditFailed)?;
            return Err(BacnetDeviceHandlerError::Unauthorized(reason));
        }

        let deadline = if request.mode == BacnetDeviceCommunicationMode::Enable {
            None
        } else {
            request
                .duration_minutes
                .filter(|minutes| *minutes > 0)
                .map(|minutes| {
                    now_unix_ms
                        .checked_add(u64::from(minutes) * 60_000)
                        .ok_or(BacnetDeviceHandlerError::InvalidDuration)
                })
                .transpose()?
        };
        let next = match request.mode {
            BacnetDeviceCommunicationMode::Enable => BacnetDeviceCommunicationState::Enabled,
            BacnetDeviceCommunicationMode::Disable => BacnetDeviceCommunicationState::Disabled {
                until_unix_ms: deadline,
            },
            BacnetDeviceCommunicationMode::DisableInitiation => {
                BacnetDeviceCommunicationState::DisableInitiation {
                    until_unix_ms: deadline,
                }
            }
        };
        let event = BacnetDeviceAuditEvent {
            generation,
            principal_id: principal_id.to_owned(),
            peer_id: peer_id.to_owned(),
            operation: authorization.operation,
            outcome: "accepted".to_owned(),
            reason: if indefinite {
                "indefinite control explicitly authorized".to_owned()
            } else {
                "BACnet DCC".to_owned()
            },
        };
        audit(&event).map_err(BacnetDeviceHandlerError::AuditFailed)?;
        self.communication = next;
        Ok(())
    }

    pub fn reinitialize<Authorize, Audit>(
        &mut self,
        context: BacnetDeviceRequestContext<'_>,
        operation: BacnetReinitializeOperation,
        authorize: Authorize,
        audit: Audit,
    ) -> Result<BacnetDeviceIntent, BacnetDeviceHandlerError>
    where
        Authorize: FnMut(&BacnetDeviceAuthorization) -> Result<(), String>,
        Audit: FnMut(&BacnetDeviceAuditEvent) -> Result<(), String>,
    {
        self.reinitialize_with_warm_restart_support(context, operation, true, authorize, audit)
    }

    /// Niagara DeviceHandler uses WarmStart only when the platform permits a
    /// warm station restart; otherwise it executes the ColdStart path.
    pub fn reinitialize_with_warm_restart_support<Authorize, Audit>(
        &mut self,
        context: BacnetDeviceRequestContext<'_>,
        operation: BacnetReinitializeOperation,
        warm_restart_supported: bool,
        mut authorize: Authorize,
        mut audit: Audit,
    ) -> Result<BacnetDeviceIntent, BacnetDeviceHandlerError>
    where
        Authorize: FnMut(&BacnetDeviceAuthorization) -> Result<(), String>,
        Audit: FnMut(&BacnetDeviceAuditEvent) -> Result<(), String>,
    {
        let BacnetDeviceRequestContext {
            generation,
            principal_id,
            peer_id,
        } = context;
        self.check_generation(generation)?;
        validate_identity(principal_id, peer_id)?;
        if self.pending_restart.is_some() {
            return Err(BacnetDeviceHandlerError::InvalidTransition);
        }
        let requires_communication_enabled = matches!(
            operation,
            BacnetReinitializeOperation::StartBackup
                | BacnetReinitializeOperation::StartRestore
                | BacnetReinitializeOperation::EndBackup
                | BacnetReinitializeOperation::EndRestore
                | BacnetReinitializeOperation::AbortRestore
        );
        if requires_communication_enabled && !self.communication.permits_communication() {
            return Err(BacnetDeviceHandlerError::CommunicationDisabled);
        }

        let operation_name = match operation {
            BacnetReinitializeOperation::ColdStart => "device_cold_restart",
            BacnetReinitializeOperation::WarmStart => "device_warm_restart",
            BacnetReinitializeOperation::StartBackup => "device_backup_start",
            BacnetReinitializeOperation::EndBackup => "device_backup_end",
            BacnetReinitializeOperation::StartRestore => "device_restore_start",
            BacnetReinitializeOperation::EndRestore => "device_restore_end",
            BacnetReinitializeOperation::AbortRestore => "device_restore_abort",
        };
        let authorization = BacnetDeviceAuthorization {
            generation,
            principal_id: principal_id.to_owned(),
            peer_id: peer_id.to_owned(),
            operation: operation_name.to_owned(),
            requires_indefinite_grant: false,
            requires_export_license: true,
            requires_reinitialize_allowed: true,
            requires_communication_enabled,
            requires_operational_device: matches!(
                operation,
                BacnetReinitializeOperation::StartBackup
                    | BacnetReinitializeOperation::StartRestore
            ),
        };
        if let Err(reason) = authorize(&authorization) {
            let event = BacnetDeviceAuditEvent {
                generation,
                principal_id: principal_id.to_owned(),
                peer_id: peer_id.to_owned(),
                operation: authorization.operation.clone(),
                outcome: "denied".to_owned(),
                reason: reason.clone(),
            };
            audit(&event).map_err(BacnetDeviceHandlerError::AuditFailed)?;
            return Err(BacnetDeviceHandlerError::Unauthorized(reason));
        }

        let (next_phase, intent) = match (&self.backup_restore, operation) {
            (BacnetBackupRestorePhase::Idle, BacnetReinitializeOperation::StartBackup) => (
                BacnetBackupRestorePhase::BackupStarted {
                    principal_id: principal_id.to_owned(),
                    peer_id: peer_id.to_owned(),
                    generation,
                },
                BacnetDeviceIntent::BeginBackup,
            ),
            (
                BacnetBackupRestorePhase::BackupStarted {
                    principal_id: owner,
                    peer_id: owner_peer,
                    generation: active,
                },
                BacnetReinitializeOperation::EndBackup,
            ) if *active == generation && owner == principal_id && owner_peer == peer_id => (
                BacnetBackupRestorePhase::Idle,
                BacnetDeviceIntent::FinishBackup,
            ),
            (BacnetBackupRestorePhase::Idle, BacnetReinitializeOperation::StartRestore) => (
                BacnetBackupRestorePhase::RestoreStarted {
                    principal_id: principal_id.to_owned(),
                    peer_id: peer_id.to_owned(),
                    generation,
                },
                BacnetDeviceIntent::BeginRestore,
            ),
            (
                BacnetBackupRestorePhase::RestoreStarted {
                    principal_id: owner,
                    peer_id: owner_peer,
                    generation: active,
                },
                BacnetReinitializeOperation::EndRestore,
            ) if *active == generation
                && owner == principal_id
                && owner_peer == peer_id
                && self.backup_file_id.is_none() =>
            {
                // Niagara acknowledges EndRestore before the asynchronous
                // StartRestore task has created its File object, but does not
                // finish the restore session until that object exists.
                (self.backup_restore.clone(), BacnetDeviceIntent::None)
            }
            (
                BacnetBackupRestorePhase::RestoreStarted {
                    principal_id: owner,
                    peer_id: owner_peer,
                    generation: active,
                },
                BacnetReinitializeOperation::EndRestore,
            ) if *active == generation && owner == principal_id && owner_peer == peer_id => (
                BacnetBackupRestorePhase::Idle,
                BacnetDeviceIntent::FinishRestore,
            ),
            (
                BacnetBackupRestorePhase::RestoreStarted {
                    principal_id: owner,
                    peer_id: owner_peer,
                    generation: active,
                },
                BacnetReinitializeOperation::AbortRestore,
            ) if *active == generation && owner == principal_id && owner_peer == peer_id => (
                BacnetBackupRestorePhase::Idle,
                BacnetDeviceIntent::AbortRestore,
            ),
            (_, BacnetReinitializeOperation::ColdStart) => {
                (self.backup_restore.clone(), BacnetDeviceIntent::ColdRestart)
            }
            (_, BacnetReinitializeOperation::WarmStart) => (
                self.backup_restore.clone(),
                if warm_restart_supported {
                    BacnetDeviceIntent::WarmRestart
                } else {
                    BacnetDeviceIntent::ColdRestart
                },
            ),
            _ => return Err(BacnetDeviceHandlerError::InvalidTransition),
        };

        let event = BacnetDeviceAuditEvent {
            generation,
            principal_id: principal_id.to_owned(),
            peer_id: peer_id.to_owned(),
            operation: operation_name.to_owned(),
            outcome: "accepted".to_owned(),
            reason: "BACnet ReinitializeDevice state transition".to_owned(),
        };
        audit(&event).map_err(BacnetDeviceHandlerError::AuditFailed)?;
        self.backup_restore = next_phase;
        self.pending_restart = match &intent {
            BacnetDeviceIntent::ColdRestart => Some(BacnetReinitializeOperation::ColdStart),
            BacnetDeviceIntent::WarmRestart => Some(BacnetReinitializeOperation::WarmStart),
            _ => None,
        };
        Ok(intent)
    }

    pub fn acknowledge_restart_intent(
        &mut self,
        generation: u64,
    ) -> Result<Option<BacnetReinitializeOperation>, BacnetDeviceHandlerError> {
        self.check_generation(generation)?;
        Ok(self.pending_restart.take())
    }

    fn check_generation(&self, generation: u64) -> Result<(), BacnetDeviceHandlerError> {
        if generation != self.generation {
            return Err(BacnetDeviceHandlerError::StaleGeneration);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetDeviceAuthorization {
    pub generation: u64,
    pub principal_id: String,
    pub peer_id: String,
    pub operation: String,
    pub requires_indefinite_grant: bool,
    pub requires_export_license: bool,
    pub requires_reinitialize_allowed: bool,
    pub requires_communication_enabled: bool,
    pub requires_operational_device: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetDeviceHandlerError {
    StaleGeneration,
    InvalidIdentity,
    InvalidDuration,
    Unauthorized(String),
    AuditFailed(String),
    CommunicationDisabled,
    InvalidTransition,
}

fn validate_identity(principal_id: &str, peer_id: &str) -> Result<(), BacnetDeviceHandlerError> {
    let valid = |value: &str| {
        !value.is_empty()
            && value.len() <= BACNET_DEVICE_REASON_MAX_BYTES
            && !value.chars().any(char::is_control)
    };
    if valid(principal_id) && valid(peer_id) {
        Ok(())
    } else {
        Err(BacnetDeviceHandlerError::InvalidIdentity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow(_: &BacnetDeviceAuthorization) -> Result<(), String> {
        Ok(())
    }
    fn audit(_: &BacnetDeviceAuditEvent) -> Result<(), String> {
        Ok(())
    }

    #[test]
    fn dcc_disable_expires_and_reenables_automatically() {
        let mut state = BacnetDeviceHandlerState::new(4);
        state
            .apply_communication_control(
                BacnetDeviceRequestContext {
                    generation: 4,
                    principal_id: "operator",
                    peer_id: "udp:10.0.0.2",
                },
                BacnetDeviceCommunicationControlRequest {
                    mode: BacnetDeviceCommunicationMode::Disable,
                    duration_minutes: Some(2),
                },
                1_000,
                allow,
                audit,
            )
            .unwrap();
        assert!(!state.communication.permits_communication());
        assert!(!state.expire_communication_control(120_999));
        assert!(state.expire_communication_control(121_000));
        assert!(state.communication.permits_communication());
    }

    #[test]
    fn indefinite_dcc_requires_explicit_authorization_and_audit_before_mutation() {
        let mut state = BacnetDeviceHandlerState::new(1);
        let denied = state.apply_communication_control(
            BacnetDeviceRequestContext {
                generation: 1,
                principal_id: "operator",
                peer_id: "udp:peer",
            },
            BacnetDeviceCommunicationControlRequest {
                mode: BacnetDeviceCommunicationMode::Disable,
                duration_minutes: None,
            },
            0,
            |auth| {
                if auth.requires_indefinite_grant {
                    Err("indefinite DCC denied".into())
                } else {
                    Ok(())
                }
            },
            audit,
        );
        assert!(matches!(
            denied,
            Err(BacnetDeviceHandlerError::Unauthorized(_))
        ));
        assert_eq!(state.communication, BacnetDeviceCommunicationState::Enabled);
        let audit_failed = state.apply_communication_control(
            BacnetDeviceRequestContext {
                generation: 1,
                principal_id: "admin",
                peer_id: "udp:peer",
            },
            BacnetDeviceCommunicationControlRequest {
                mode: BacnetDeviceCommunicationMode::Disable,
                duration_minutes: None,
            },
            0,
            allow,
            |_| Err("journal unavailable".into()),
        );
        assert!(matches!(
            audit_failed,
            Err(BacnetDeviceHandlerError::AuditFailed(_))
        ));
        assert_eq!(state.communication, BacnetDeviceCommunicationState::Enabled);
    }

    #[test]
    fn dcc_enable_is_immediate_and_cancels_the_existing_duration() {
        let mut state = BacnetDeviceHandlerState::new(2);
        state
            .apply_communication_control(
                BacnetDeviceRequestContext {
                    generation: 2,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetDeviceCommunicationControlRequest {
                    mode: BacnetDeviceCommunicationMode::Disable,
                    duration_minutes: Some(5),
                },
                0,
                allow,
                audit,
            )
            .unwrap();
        let result = state.apply_communication_control(
            BacnetDeviceRequestContext {
                generation: 2,
                principal_id: "admin",
                peer_id: "udp:peer",
            },
            BacnetDeviceCommunicationControlRequest {
                mode: BacnetDeviceCommunicationMode::Enable,
                duration_minutes: Some(1),
            },
            0,
            allow,
            audit,
        );
        assert_eq!(result, Ok(()));
        assert_eq!(state.communication, BacnetDeviceCommunicationState::Enabled);
        state
            .apply_communication_control(
                BacnetDeviceRequestContext {
                    generation: 2,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetDeviceCommunicationControlRequest {
                    mode: BacnetDeviceCommunicationMode::Disable,
                    duration_minutes: Some(1),
                },
                0,
                allow,
                audit,
            )
            .unwrap();
        state
            .apply_communication_control(
                BacnetDeviceRequestContext {
                    generation: 2,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetDeviceCommunicationControlRequest {
                    mode: BacnetDeviceCommunicationMode::Enable,
                    duration_minutes: None,
                },
                0,
                allow,
                audit,
            )
            .unwrap();
        assert!(state.communication.permits_communication());
    }

    #[test]
    fn reinitialize_gates_match_niagara_service_semantics() {
        let mut state = BacnetDeviceHandlerState::new(11);
        state
            .apply_communication_control(
                BacnetDeviceRequestContext {
                    generation: 11,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetDeviceCommunicationControlRequest {
                    mode: BacnetDeviceCommunicationMode::Disable,
                    duration_minutes: None,
                },
                0,
                allow,
                audit,
            )
            .unwrap();

        // StartBackup is blocked while BACnet communication execution is disabled.
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 11,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::StartBackup,
                allow,
                audit
            ),
            Err(BacnetDeviceHandlerError::CommunicationDisabled)
        );
        // Cold/warm restart is not blocked by DCC's communication-execution gate.
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 11,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::ColdStart,
                allow,
                audit
            ),
            Ok(BacnetDeviceIntent::ColdRestart)
        );
    }

    #[test]
    fn end_backup_obeys_niagara_communication_execution_gate() {
        let context = BacnetDeviceRequestContext {
            generation: 12,
            principal_id: "admin",
            peer_id: "udp:peer",
        };
        let mut disabled = BacnetDeviceHandlerState::new(12);
        assert_eq!(
            disabled.reinitialize(
                context,
                BacnetReinitializeOperation::StartBackup,
                allow,
                audit,
            ),
            Ok(BacnetDeviceIntent::BeginBackup)
        );
        disabled
            .apply_communication_control(
                context,
                BacnetDeviceCommunicationControlRequest {
                    mode: BacnetDeviceCommunicationMode::Disable,
                    duration_minutes: None,
                },
                0,
                allow,
                audit,
            )
            .unwrap();
        assert_eq!(
            disabled.reinitialize(
                context,
                BacnetReinitializeOperation::EndBackup,
                allow,
                audit,
            ),
            Err(BacnetDeviceHandlerError::CommunicationDisabled)
        );

        let mut initiation_disabled = BacnetDeviceHandlerState::new(12);
        assert_eq!(
            initiation_disabled.reinitialize(
                context,
                BacnetReinitializeOperation::StartBackup,
                allow,
                audit,
            ),
            Ok(BacnetDeviceIntent::BeginBackup)
        );
        initiation_disabled
            .apply_communication_control(
                context,
                BacnetDeviceCommunicationControlRequest {
                    mode: BacnetDeviceCommunicationMode::DisableInitiation,
                    duration_minutes: None,
                },
                0,
                allow,
                audit,
            )
            .unwrap();
        assert_eq!(
            initiation_disabled.reinitialize(
                context,
                BacnetReinitializeOperation::EndBackup,
                allow,
                audit,
            ),
            Ok(BacnetDeviceIntent::FinishBackup)
        );
    }

    #[test]
    fn restart_is_not_blocked_by_an_active_backup_restore_session() {
        let mut state = BacnetDeviceHandlerState::new(14);
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 14,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::StartBackup,
                allow,
                audit,
            ),
            Ok(BacnetDeviceIntent::BeginBackup)
        );
        let phase_before_restart = state.backup_restore.clone();
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 14,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::WarmStart,
                allow,
                audit,
            ),
            Ok(BacnetDeviceIntent::WarmRestart)
        );
        assert_eq!(state.backup_restore, phase_before_restart);
        assert_eq!(
            state.pending_restart,
            Some(BacnetReinitializeOperation::WarmStart)
        );
    }

    #[test]
    fn warm_start_falls_back_to_cold_start_when_platform_disallows_station_restart() {
        let mut state = BacnetDeviceHandlerState::new(14);
        let intent = state
            .reinitialize_with_warm_restart_support(
                BacnetDeviceRequestContext {
                    generation: 14,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::WarmStart,
                false,
                allow,
                audit,
            )
            .unwrap();
        assert_eq!(intent, BacnetDeviceIntent::ColdRestart);
        assert_eq!(
            state.pending_restart,
            Some(BacnetReinitializeOperation::ColdStart)
        );

        let mut warm_capable = BacnetDeviceHandlerState::new(15);
        let intent = warm_capable
            .reinitialize_with_warm_restart_support(
                BacnetDeviceRequestContext {
                    generation: 15,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::WarmStart,
                true,
                allow,
                audit,
            )
            .unwrap();
        assert_eq!(intent, BacnetDeviceIntent::WarmRestart);
        assert_eq!(
            warm_capable.pending_restart,
            Some(BacnetReinitializeOperation::WarmStart)
        );
    }

    #[test]
    fn backup_restore_are_ordered_sessions_and_generation_fenced() {
        let mut state = BacnetDeviceHandlerState::new(7);
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 7,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::EndBackup,
                allow,
                audit
            ),
            Err(BacnetDeviceHandlerError::InvalidTransition)
        );
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 7,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::StartBackup,
                allow,
                audit
            ),
            Ok(BacnetDeviceIntent::BeginBackup)
        );
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 7,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::StartRestore,
                allow,
                audit
            ),
            Err(BacnetDeviceHandlerError::InvalidTransition)
        );
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 7,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::EndBackup,
                allow,
                audit
            ),
            Ok(BacnetDeviceIntent::FinishBackup)
        );
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 7,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::StartRestore,
                allow,
                audit
            ),
            Ok(BacnetDeviceIntent::BeginRestore)
        );
        assert!(state.set_backup_file_id(Some(BacnetObjectId {
            object_type: 10,
            instance: 4,
        })));
        state.activate_generation(8).unwrap();
        assert!(state.backup_file_id.is_none());
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 7,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::EndRestore,
                allow,
                audit
            ),
            Err(BacnetDeviceHandlerError::StaleGeneration)
        );
        assert_eq!(state.backup_restore, BacnetBackupRestorePhase::Idle);
    }

    #[test]
    fn end_restore_before_async_backup_file_creation_is_acknowledged_without_finishing() {
        let context = BacnetDeviceRequestContext {
            generation: 15,
            principal_id: "admin",
            peer_id: "udp:peer",
        };
        let mut state = BacnetDeviceHandlerState::new(15);
        assert_eq!(
            state.reinitialize(
                context,
                BacnetReinitializeOperation::StartRestore,
                allow,
                audit,
            ),
            Ok(BacnetDeviceIntent::BeginRestore)
        );
        assert_eq!(
            state.reinitialize(
                context,
                BacnetReinitializeOperation::EndRestore,
                allow,
                audit,
            ),
            Ok(BacnetDeviceIntent::None)
        );
        assert!(matches!(
            &state.backup_restore,
            &BacnetBackupRestorePhase::RestoreStarted { .. }
        ));

        assert!(state.set_backup_file_id(Some(BacnetObjectId {
            object_type: 10,
            instance: 9,
        })));
        assert_eq!(
            state.reinitialize(
                context,
                BacnetReinitializeOperation::EndRestore,
                allow,
                audit,
            ),
            Ok(BacnetDeviceIntent::FinishRestore)
        );
        assert_eq!(state.backup_restore, BacnetBackupRestorePhase::Idle);
    }

    #[test]
    fn abort_restore_is_a_distinct_terminal_transition() {
        let mut state = BacnetDeviceHandlerState::new(5);
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 5,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::AbortRestore,
                allow,
                audit
            ),
            Err(BacnetDeviceHandlerError::InvalidTransition)
        );
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 5,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::StartRestore,
                allow,
                audit
            ),
            Ok(BacnetDeviceIntent::BeginRestore)
        );
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 5,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::AbortRestore,
                allow,
                audit
            ),
            Ok(BacnetDeviceIntent::AbortRestore)
        );
        assert_eq!(state.backup_restore, BacnetBackupRestorePhase::Idle);
    }

    #[test]
    fn backup_restore_end_must_match_the_starting_principal_and_peer() {
        let mut state = BacnetDeviceHandlerState::new(6);
        state
            .reinitialize(
                BacnetDeviceRequestContext {
                    generation: 6,
                    principal_id: "admin",
                    peer_id: "udp:peer-a",
                },
                BacnetReinitializeOperation::StartBackup,
                allow,
                audit,
            )
            .unwrap();
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 6,
                    principal_id: "admin",
                    peer_id: "udp:peer-b",
                },
                BacnetReinitializeOperation::EndBackup,
                allow,
                audit
            ),
            Err(BacnetDeviceHandlerError::InvalidTransition)
        );
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 6,
                    principal_id: "admin",
                    peer_id: "udp:peer-a",
                },
                BacnetReinitializeOperation::EndBackup,
                allow,
                audit
            ),
            Ok(BacnetDeviceIntent::FinishBackup)
        );
    }

    #[test]
    fn reset_is_only_audited_intent_and_never_executed_inside_handler() {
        let mut state = BacnetDeviceHandlerState::new(3);
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 3,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::WarmStart,
                allow,
                audit
            ),
            Ok(BacnetDeviceIntent::WarmRestart)
        );
        assert_eq!(
            state.pending_restart,
            Some(BacnetReinitializeOperation::WarmStart)
        );
        assert_eq!(
            state.acknowledge_restart_intent(3),
            Ok(Some(BacnetReinitializeOperation::WarmStart))
        );
        assert_eq!(state.pending_restart, None);
    }

    #[test]
    fn failed_audit_does_not_advance_backup_restore_phase() {
        let mut state = BacnetDeviceHandlerState::new(9);
        let result = state.reinitialize(
            BacnetDeviceRequestContext {
                generation: 9,
                principal_id: "admin",
                peer_id: "udp:peer",
            },
            BacnetReinitializeOperation::StartBackup,
            allow,
            |_| Err("audit storage offline".into()),
        );
        assert_eq!(
            result,
            Err(BacnetDeviceHandlerError::AuditFailed(
                "audit storage offline".into()
            ))
        );
        assert_eq!(state.backup_restore, BacnetBackupRestorePhase::Idle);
    }

    #[test]
    fn backup_file_communication_timestamp_matches_niagara_file_handler_gate() {
        let mut state = BacnetDeviceHandlerState::new(13);
        let backup_file = BacnetObjectId {
            object_type: 10,
            instance: 9,
        };
        let other_file = BacnetObjectId {
            object_type: 10,
            instance: 10,
        };
        let non_file_object = BacnetObjectId {
            object_type: 8,
            instance: 9,
        };
        assert!(!state.set_backup_file_id(Some(non_file_object)));
        assert!(state.set_backup_file_id(Some(backup_file)));
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 13,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::StartBackup,
                allow,
                |_| Ok(()),
            ),
            Ok(BacnetDeviceIntent::BeginBackup)
        );
        assert!(state.note_backup_file_communication(backup_file, 123_000));
        assert_eq!(state.last_backup_communication_unix_ms(), Some(123_000));
        assert!(!state.note_backup_file_communication(other_file, 124_000));
        assert_eq!(state.last_backup_communication_unix_ms(), Some(123_000));
        assert_eq!(
            state.reinitialize(
                BacnetDeviceRequestContext {
                    generation: 13,
                    principal_id: "admin",
                    peer_id: "udp:peer",
                },
                BacnetReinitializeOperation::EndBackup,
                allow,
                |_| Ok(()),
            ),
            Ok(BacnetDeviceIntent::FinishBackup)
        );
        assert!(!state.note_backup_file_communication(backup_file, 125_000));
    }
}

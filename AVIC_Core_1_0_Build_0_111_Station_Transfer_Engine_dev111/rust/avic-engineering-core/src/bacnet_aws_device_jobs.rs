//! Niagara bacnetAws Device Manager job orchestration port.
//!
//! Covers BDeviceCommControlJob, BReinitializeDeviceJob,
//! BBacnetCreateObjectJob and BBacnetDeleteObjectJob. Rust owns authorization,
//! durable job state, per-object Station commit ordering and generation fencing.
//! The C Worker receives only a validated BACnet service operation; it never
//! resolves Station components, writes the engineering model or owns secrets.

use crate::bacnet_aws::{
    BacnetAwsCommunicationControlPlan, BacnetAwsCreateObjectsPlan, BacnetAwsDeleteObjectsPlan,
    BacnetAwsError, BacnetAwsReinitializePlan,
};
use serde::{Deserialize, Serialize};

pub const BACNET_AWS_DEVICE_JOB_MAX_ITEMS: usize = 512;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAwsDeviceJobOperation {
    CommunicationControl(BacnetAwsCommunicationControlPlan),
    Reinitialize(BacnetAwsReinitializePlan),
    CreateObjects(BacnetAwsCreateObjectsPlan),
    DeleteObjects(BacnetAwsDeleteObjectsPlan),
}

impl BacnetAwsDeviceJobOperation {
    fn validate(&self, generation: u64) -> Result<(), BacnetAwsDeviceJobError> {
        let target_generation = match self {
            Self::CommunicationControl(plan) => {
                plan.validate()
                    .map_err(BacnetAwsDeviceJobError::PlanRejected)?;
                plan.target.generation
            }
            Self::Reinitialize(plan) => {
                plan.validate()
                    .map_err(BacnetAwsDeviceJobError::PlanRejected)?;
                plan.target.generation
            }
            Self::CreateObjects(plan) => {
                plan.validate()
                    .map_err(BacnetAwsDeviceJobError::PlanRejected)?;
                plan.target.generation
            }
            Self::DeleteObjects(plan) => {
                plan.validate()
                    .map_err(BacnetAwsDeviceJobError::PlanRejected)?;
                plan.target.generation
            }
        };
        if target_generation != generation {
            return Err(BacnetAwsDeviceJobError::StaleGeneration);
        }
        let count = self.item_count();
        if count == 0 || count > BACNET_AWS_DEVICE_JOB_MAX_ITEMS {
            return Err(BacnetAwsDeviceJobError::InvalidOperation);
        }
        Ok(())
    }

    fn item_count(&self) -> usize {
        match self {
            Self::CommunicationControl(_) | Self::Reinitialize(_) => 1,
            Self::CreateObjects(plan) => plan.objects.len(),
            Self::DeleteObjects(plan) => plan.objects.len(),
        }
    }

    fn target(&self) -> &crate::bacnet_aws::BacnetAwsDeviceTarget {
        match self {
            Self::CommunicationControl(plan) => &plan.target,
            Self::Reinitialize(plan) => &plan.target,
            Self::CreateObjects(plan) => &plan.target,
            Self::DeleteObjects(plan) => &plan.target,
        }
    }

    fn secret_ref(&self) -> Option<&str> {
        match self {
            Self::CommunicationControl(plan) => plan.secret_ref.as_deref(),
            Self::Reinitialize(plan) => plan.secret_ref.as_deref(),
            Self::CreateObjects(_) | Self::DeleteObjects(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetAwsDeviceJobPhase {
    Prepared,
    AwaitingResponse,
    Completed,
    Failed,
    ReconciliationRequired,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsConfirmedObject {
    pub object_type: u16,
    pub instance: u32,
    /// Present for a deleted Station component. Create allocates its local
    /// component identity only after the remote CreateObject ACK is committed.
    pub station_component_id: Option<String>,
    pub created: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsDeviceJobFailure {
    pub code: String,
    pub message: String,
    pub item_index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAwsDeviceServiceOutcome {
    SimpleAck,
    CreateObjectAck { object_type: u16, instance: u32 },
    Error { error_class: u16, error_code: u16 },
    Reject { reason: u8 },
    Abort { reason: u8 },
    Timeout,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAwsDeviceJobCommandKind {
    DeviceCommunicationControl {
        command: crate::bacnet_aws::BacnetAwsCommunicationControl,
        duration_minutes: u16,
        character_set: crate::bacnet_aws::BacnetAwsCharacterSet,
        secret_ref: Option<String>,
    },
    ReinitializeDevice {
        command: crate::bacnet_aws::BacnetAwsReinitializeCommand,
        character_set: crate::bacnet_aws::BacnetAwsCharacterSet,
        secret_ref: Option<String>,
    },
    CreateObject {
        object_type: u16,
        instance: u32,
        object_name: String,
    },
    DeleteObject {
        object_type: u16,
        instance: u32,
        station_component_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsDeviceJobCommand {
    pub command_id: String,
    pub target: crate::bacnet_aws::BacnetAwsDeviceTarget,
    pub station_generation: u64,
    pub worker_generation: u64,
    pub item_index: usize,
    pub operation: BacnetAwsDeviceJobCommandKind,
}

impl BacnetAwsDeviceJobCommand {
    /// Translate the Station-owned command into the strict C Worker payload.
    /// No Station component IDs or secret material cross this boundary.
    pub fn to_worker_payload(
        &self,
        timeout_ms: u64,
    ) -> Result<serde_json::Value, BacnetAwsDeviceJobError> {
        if timeout_ms < 100
            || timeout_ms > 30_000
            || self.station_generation == 0
            || self.worker_generation == 0
            || self.target.generation != self.station_generation
        {
            return Err(BacnetAwsDeviceJobError::StaleGeneration);
        }
        self.target
            .validate()
            .map_err(BacnetAwsDeviceJobError::PlanRejected)?;
        if self.command_id.is_empty() || self.command_id.len() > 128 {
            return Err(BacnetAwsDeviceJobError::InvalidCommandIdentity);
        }
        let base = serde_json::json!({
            "command_id": self.command_id,
            "device_instance": self.target.device_instance,
            "timeout_ms": timeout_ms
        });
        let mut payload = match &self.operation {
            BacnetAwsDeviceJobCommandKind::DeviceCommunicationControl {
                command,
                duration_minutes,
                secret_ref,
                ..
            } => {
                if secret_ref.is_some() {
                    return Err(BacnetAwsDeviceJobError::SecretBrokerRequired);
                }
                serde_json::json!({
                    "action": "device_communication_control",
                    "command": match command {
                        crate::bacnet_aws::BacnetAwsCommunicationControl::Enable => "enable",
                        crate::bacnet_aws::BacnetAwsCommunicationControl::Disable => "disable",
                        crate::bacnet_aws::BacnetAwsCommunicationControl::DisableInitiation => "disable_initiation",
                    },
                    "duration_minutes": duration_minutes
                })
            }
            BacnetAwsDeviceJobCommandKind::ReinitializeDevice {
                command,
                secret_ref,
                ..
            } => {
                if secret_ref.is_some() {
                    return Err(BacnetAwsDeviceJobError::SecretBrokerRequired);
                }
                serde_json::json!({
                    "action": "reinitialize_device",
                    "command": match command {
                        crate::bacnet_aws::BacnetAwsReinitializeCommand::ColdStart => "cold_start",
                        crate::bacnet_aws::BacnetAwsReinitializeCommand::WarmStart => "warm_start",
                    }
                })
            }
            BacnetAwsDeviceJobCommandKind::CreateObject {
                object_type,
                instance,
                ..
            } => serde_json::json!({
                "action": "create_object",
                "object_type": object_type,
                "object_instance": instance
            }),
            BacnetAwsDeviceJobCommandKind::DeleteObject {
                object_type,
                instance,
                ..
            } => serde_json::json!({
                "action": "delete_object",
                "object_type": object_type,
                "object_instance": instance
            }),
        };
        let object = payload
            .as_object_mut()
            .ok_or(BacnetAwsDeviceJobError::InvalidOperation)?;
        for (key, value) in base
            .as_object()
            .ok_or(BacnetAwsDeviceJobError::InvalidOperation)?
        {
            object.insert(key.clone(), value.clone());
        }
        Ok(payload)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsDeviceJob {
    pub job_id: String,
    pub generation: u64,
    pub phase: BacnetAwsDeviceJobPhase,
    pub operation: BacnetAwsDeviceJobOperation,
    pub next_item_index: usize,
    pub pending_command_id: Option<String>,
    pub pending_worker_generation: Option<u64>,
    pub confirmed_objects: Vec<BacnetAwsConfirmedObject>,
    pub failure: Option<BacnetAwsDeviceJobFailure>,
}

impl BacnetAwsDeviceJob {
    pub fn new(
        job_id: impl Into<String>,
        generation: u64,
        operation: BacnetAwsDeviceJobOperation,
    ) -> Result<Self, BacnetAwsDeviceJobError> {
        let job_id = job_id.into();
        if job_id.is_empty()
            || job_id.len() > 128
            || !job_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
            || generation == 0
        {
            return Err(BacnetAwsDeviceJobError::InvalidJobIdentity);
        }
        operation.validate(generation)?;
        Ok(Self {
            job_id,
            generation,
            phase: BacnetAwsDeviceJobPhase::Prepared,
            operation,
            next_item_index: 0,
            pending_command_id: None,
            pending_worker_generation: None,
            confirmed_objects: Vec::new(),
            failure: None,
        })
    }

    /// Build exactly one confirmed BACnet service command. The caller must
    /// durably persist this AwaitingResponse transition and reserve command_id
    /// before dispatching it through the existing authenticated Worker channel.
    pub fn prepare_next_command(
        &mut self,
        command_id: impl Into<String>,
        active_generation: u64,
        worker_generation: u64,
    ) -> Result<BacnetAwsDeviceJobCommand, BacnetAwsDeviceJobError> {
        if self.phase != BacnetAwsDeviceJobPhase::Prepared
            || self.pending_command_id.is_some()
            || self.pending_worker_generation.is_some()
        {
            return Err(BacnetAwsDeviceJobError::WrongPhase);
        }
        if active_generation != self.generation || worker_generation == 0 {
            return Err(BacnetAwsDeviceJobError::StaleGeneration);
        }
        let command_id = command_id.into();
        if command_id.is_empty()
            || command_id.len() > 128
            || !command_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
        {
            return Err(BacnetAwsDeviceJobError::InvalidCommandIdentity);
        }
        if self.next_item_index >= self.operation.item_count() {
            return Err(BacnetAwsDeviceJobError::WrongPhase);
        }

        let target = self.operation.target().clone();
        let operation = match &self.operation {
            BacnetAwsDeviceJobOperation::CommunicationControl(plan) => {
                BacnetAwsDeviceJobCommandKind::DeviceCommunicationControl {
                    command: plan.command,
                    duration_minutes: plan.duration_minutes,
                    character_set: plan.character_set,
                    // This is an opaque SecretStore handle, never password data.
                    secret_ref: plan.secret_ref.clone(),
                }
            }
            BacnetAwsDeviceJobOperation::Reinitialize(plan) => {
                BacnetAwsDeviceJobCommandKind::ReinitializeDevice {
                    command: plan.command,
                    character_set: plan.character_set,
                    secret_ref: plan.secret_ref.clone(),
                }
            }
            BacnetAwsDeviceJobOperation::CreateObjects(plan) => {
                let item = plan
                    .objects
                    .get(self.next_item_index)
                    .ok_or(BacnetAwsDeviceJobError::InvalidOperation)?;
                BacnetAwsDeviceJobCommandKind::CreateObject {
                    object_type: item.object_type,
                    instance: item.instance,
                    object_name: item.object_name.clone(),
                }
            }
            BacnetAwsDeviceJobOperation::DeleteObjects(plan) => {
                let item = plan
                    .objects
                    .get(self.next_item_index)
                    .ok_or(BacnetAwsDeviceJobError::InvalidOperation)?;
                BacnetAwsDeviceJobCommandKind::DeleteObject {
                    object_type: item.object_type,
                    instance: item.instance,
                    station_component_id: item.station_component_id.clone(),
                }
            }
        };
        let command = BacnetAwsDeviceJobCommand {
            command_id: command_id.clone(),
            target,
            station_generation: self.generation,
            worker_generation,
            item_index: self.next_item_index,
            operation,
        };
        self.pending_command_id = Some(command_id);
        self.pending_worker_generation = Some(worker_generation);
        self.phase = BacnetAwsDeviceJobPhase::AwaitingResponse;
        Ok(command)
    }

    /// Settle only the exact command and Worker generation that were reserved.
    /// A timeout is ambiguous and never advances the local Station model.
    pub fn settle(
        &mut self,
        command_id: &str,
        active_generation: u64,
        worker_generation: u64,
        outcome: BacnetAwsDeviceServiceOutcome,
    ) -> Result<BacnetAwsDeviceJobPhase, BacnetAwsDeviceJobError> {
        if self.phase != BacnetAwsDeviceJobPhase::AwaitingResponse
            || self.pending_command_id.as_deref() != Some(command_id)
            || self.pending_worker_generation != Some(worker_generation)
        {
            return Err(BacnetAwsDeviceJobError::StaleCommand);
        }
        if active_generation != self.generation || worker_generation == 0 {
            self.phase = BacnetAwsDeviceJobPhase::ReconciliationRequired;
            self.failure = Some(BacnetAwsDeviceJobFailure {
                code: "stale_generation".to_owned(),
                message: "BACnet response arrived after Station or Worker generation changed"
                    .to_owned(),
                item_index: self.next_item_index,
            });
            self.clear_pending();
            return Ok(self.phase);
        }

        match outcome {
            BacnetAwsDeviceServiceOutcome::Timeout => {
                self.fail_reconciliation(
                    "response_timeout",
                    "Confirmed BACnet request timed out; remote state is ambiguous",
                );
            }
            BacnetAwsDeviceServiceOutcome::Error {
                error_class,
                error_code,
            } => {
                self.fail(
                    "bacnet_error",
                    format!("BACnet Error class={error_class} code={error_code}"),
                );
            }
            BacnetAwsDeviceServiceOutcome::Reject { reason } => {
                self.fail("bacnet_reject", format!("BACnet Reject reason={reason}"));
            }
            BacnetAwsDeviceServiceOutcome::Abort { reason } => {
                self.fail_reconciliation(
                    "bacnet_abort",
                    format!("BACnet Abort reason={reason}; remote execution may be ambiguous"),
                );
            }
            BacnetAwsDeviceServiceOutcome::SimpleAck => {
                match &self.operation {
                    BacnetAwsDeviceJobOperation::CommunicationControl(_)
                    | BacnetAwsDeviceJobOperation::Reinitialize(_) => {
                        self.next_item_index = 1;
                        self.phase = BacnetAwsDeviceJobPhase::Completed;
                        self.clear_pending();
                    }
                    BacnetAwsDeviceJobOperation::DeleteObjects(plan) => {
                        let item = plan
                            .objects
                            .get(self.next_item_index)
                            .ok_or(BacnetAwsDeviceJobError::InvalidOperation)?;
                        self.confirmed_objects.push(BacnetAwsConfirmedObject {
                            object_type: item.object_type,
                            instance: item.instance,
                            station_component_id: Some(item.station_component_id.clone()),
                            created: false,
                        });
                        self.confirm_item();
                    }
                    BacnetAwsDeviceJobOperation::CreateObjects(_) => {
                        self.fail_reconciliation("create_object_ack_missing", "CreateObject requires ComplexACK with the exact created ObjectIdentifier");
                    }
                }
            }
            BacnetAwsDeviceServiceOutcome::CreateObjectAck {
                object_type,
                instance,
            } => {
                match &self.operation {
                    BacnetAwsDeviceJobOperation::CreateObjects(plan) => {
                        let item = plan
                            .objects
                            .get(self.next_item_index)
                            .ok_or(BacnetAwsDeviceJobError::InvalidOperation)?;
                        if item.object_type != object_type || item.instance != instance {
                            self.fail_reconciliation("created_object_identity_mismatch", "CreateObject ComplexACK did not match the requested ObjectIdentifier");
                        } else {
                            self.confirmed_objects.push(BacnetAwsConfirmedObject {
                                object_type,
                                instance,
                                station_component_id: None,
                                created: true,
                            });
                            self.confirm_item();
                        }
                    }
                    _ => self.fail_reconciliation(
                        "unexpected_create_object_ack",
                        "CreateObject ComplexACK received for a different operation",
                    ),
                }
            }
        }
        Ok(self.phase)
    }

    pub fn cancel(&mut self, active_generation: u64) -> Result<(), BacnetAwsDeviceJobError> {
        if active_generation != self.generation {
            return Err(BacnetAwsDeviceJobError::StaleGeneration);
        }
        if self.phase != BacnetAwsDeviceJobPhase::Prepared
            || self.pending_command_id.is_some()
            || self.pending_worker_generation.is_some()
        {
            return Err(BacnetAwsDeviceJobError::WrongPhase);
        }
        self.phase = BacnetAwsDeviceJobPhase::Cancelled;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), BacnetAwsDeviceJobError> {
        if self.job_id.is_empty()
            || self.generation == 0
            || self.next_item_index > self.operation.item_count()
            || self.confirmed_objects.len() > BACNET_AWS_DEVICE_JOB_MAX_ITEMS
            || self.failure.as_ref().is_some_and(|failure| {
                failure.code.is_empty()
                    || failure.code.len() > 128
                    || failure.message.is_empty()
                    || failure.message.len() > 512
                    || failure.item_index > self.operation.item_count()
            })
        {
            return Err(BacnetAwsDeviceJobError::InvalidOperation);
        }
        self.operation.validate(self.generation)?;
        let pending = self.pending_command_id.is_some() && self.pending_worker_generation.is_some();
        if (self.phase == BacnetAwsDeviceJobPhase::AwaitingResponse) != pending {
            return Err(BacnetAwsDeviceJobError::InvalidOperation);
        }
        if self.phase == BacnetAwsDeviceJobPhase::Completed
            && self.next_item_index != self.operation.item_count()
        {
            return Err(BacnetAwsDeviceJobError::InvalidOperation);
        }
        if self.phase == BacnetAwsDeviceJobPhase::ReconciliationRequired && self.failure.is_none() {
            return Err(BacnetAwsDeviceJobError::InvalidOperation);
        }
        Ok(())
    }

    fn confirm_item(&mut self) {
        self.next_item_index += 1;
        self.clear_pending();
        self.phase = if self.next_item_index == self.operation.item_count() {
            BacnetAwsDeviceJobPhase::Completed
        } else {
            BacnetAwsDeviceJobPhase::Prepared
        };
    }

    fn fail(&mut self, code: &str, message: String) {
        self.phase = BacnetAwsDeviceJobPhase::Failed;
        self.failure = Some(BacnetAwsDeviceJobFailure {
            code: code.to_owned(),
            message,
            item_index: self.next_item_index,
        });
        self.clear_pending();
    }

    fn fail_reconciliation(&mut self, code: &str, message: impl Into<String>) {
        self.phase = BacnetAwsDeviceJobPhase::ReconciliationRequired;
        self.failure = Some(BacnetAwsDeviceJobFailure {
            code: code.to_owned(),
            message: message.into(),
            item_index: self.next_item_index,
        });
        self.clear_pending();
    }

    fn clear_pending(&mut self) {
        self.pending_command_id = None;
        self.pending_worker_generation = None;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetAwsDeviceJobError {
    InvalidJobIdentity,
    InvalidCommandIdentity,
    InvalidOperation,
    WrongPhase,
    StaleGeneration,
    StaleCommand,
    SecretBrokerRequired,
    PlanRejected(BacnetAwsError),
}

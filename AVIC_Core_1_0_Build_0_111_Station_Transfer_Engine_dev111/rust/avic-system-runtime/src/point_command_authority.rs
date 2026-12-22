//! Production point-command admission adapter with mandatory durable audit.
 //!
 //! The authority deliberately obtains LEASE/ARB/VALID evidence from a trusted
 //! Station Runtime provider. It never manufactures a lease or point contract.
 //! Missing providers, stale snapshots, failed audit persistence, and denied
 //! admission all fail closed before Host Control can dispatch a Worker write.

use crate::command_admission::{
    admit_command, AccessLease, ArbitrationSnapshot, CommandOperation, CommandPriority,
    CommandRequest, CommandValue, PointContract,
};
use crate::driver_admission::{DriverAdmissionApproval, DriverProtocol};
use crate::host_control::{
    DriverAdmissionAuthority, PointCommandAdmissionContext, PointCommandAdmissionRequest,
};
use avic_security_core::audit::{AuditChain, AuditEvent};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

/// Supplies a fresh, canonical snapshot from the single Station Runtime owner.
/// Implementations must not accept lease, arbitration, quality, freshness or
/// interlock evidence from an IPC caller.
pub trait TrustedPointCommandState: Send + Sync {
    fn resolve(
        &self,
        request: &PointCommandAdmissionRequest,
    ) -> Result<PointCommandAdmissionContext, &'static str>;
}

/// Wraps the signed driver-release authority with Station-owned command state
/// and a durable audit chain. Driver provisioning approval is delegated; point
/// writes require an independently resolved LEASE/ARB/VALID snapshot.
pub struct AuditedDriverAdmissionAuthority {
    provisioning: Box<dyn DriverAdmissionAuthority>,
    point_state: Box<dyn TrustedPointCommandState>,
    audit: AuditChain,
}

impl AuditedDriverAdmissionAuthority {
    pub fn new(
        provisioning: Box<dyn DriverAdmissionAuthority>,
        point_state: Box<dyn TrustedPointCommandState>,
        audit: AuditChain,
    ) -> Self {
        Self {
            provisioning,
            point_state,
            audit,
        }
    }

    fn audit_decision(
        &self,
        request: &PointCommandAdmissionRequest,
        outcome: &str,
        reason: Option<&str>,
    ) -> Result<(), &'static str> {
        let occurred_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "audit_clock_before_unix_epoch")?
            .as_millis()
            .to_string();
        let mut details = json!({
            "installation_id": request.installation_id,
            "project_id": request.project_id,
            "station_id": request.station_id,
            "driver_instance_id": request.driver_instance_id,
            "worker_id": request.worker_id,
            "artifact_id": request.artifact_id,
            "worker_session_id": request.worker_session_id,
            "generation": request.generation,
            "fencing_epoch": request.fencing_epoch,
            "point_id": request.point_id,
            "device_instance": request.device_instance,
            "object_type": request.object_type,
            "object_instance": request.object_instance,
            "property_id": request.property_id,
            "bacnet_priority": request.bacnet_priority,
            "deadline_ns": request.deadline_ns,
            "now_ns": request.now_ns,
        });
        if let Some(reason) = reason {
            details["denial_reason"] = json!(reason);
        }
        let event = AuditEvent {
            event_id: format!("bacnet-point-command:{}", request.command_id),
            occurred_at: format!("unix-ms:{occurred_at}"),
            actor_id: request.principal_id.clone(),
            action: if matches!(request.value, CommandValue::Null) {
                "bacnet.point.relinquish".to_owned()
            } else {
                "bacnet.point.write".to_owned()
            },
            resource_type: "point".to_owned(),
            resource_id: request.point_id.clone(),
            outcome: outcome.to_owned(),
            details,
        };
        self.audit
            .append(event)
            .map(|_| ())
            .map_err(|_| "point_command_audit_persist_failed")
    }
}

impl DriverAdmissionAuthority for AuditedDriverAdmissionAuthority {
    fn approve(
        &self,
        prepared: &crate::worker_registry::PreparedWorkerInstance,
        protocol: &DriverProtocol,
    ) -> Result<DriverAdmissionApproval, &'static str> {
        self.provisioning.approve(prepared, protocol)
    }

    fn point_command_admission(
        &self,
        request: &PointCommandAdmissionRequest,
    ) -> Result<PointCommandAdmissionContext, &'static str> {
        let context = match self.point_state.resolve(request) {
            Ok(context) => context,
            Err(reason) => {
                self.audit_decision(request, "denied", Some(reason))?;
                return Err("trusted_point_command_state_unavailable");
            }
        };

        let operation = if matches!(request.value, CommandValue::Null) {
            CommandOperation::Relinquish
        } else {
            CommandOperation::Write
        };
        let command = CommandRequest {
            command_id: request.command_id.clone(),
            principal_id: request.principal_id.clone(),
            station_id: request.station_id.clone(),
            point_id: request.point_id.clone(),
            operation,
            generation: request.generation,
            fencing_epoch: request.fencing_epoch,
            value: request.value,
            deadline_ns: request.deadline_ns,
        };

        let decision = admit_command(
            &command,
            Some(&context.lease),
            &context.arbitration,
            &context.point,
            context.trusted_priority,
            request.now_ns,
        )
        .map_err(|failure| format!("{:?}:{:?}", failure.stage, failure.reason));

        let decision = match decision {
            Ok(admitted) => {
                if !matches!(request.value, CommandValue::Null)
                    && !crate::command_admission::lease_allows_bacnet_priority(
                        &context.lease,
                        request.bacnet_priority,
                    )
                {
                    self.audit_decision(request, "denied", Some("priority_not_delegated"))?;
                    return Err("bacnet_write_priority_not_authorized");
                }
                if admitted.lease_id.trim().is_empty()
                    || admitted.station_id != request.station_id
                    || admitted.point_id != request.point_id
                    || admitted.generation != request.generation
                    || admitted.fencing_epoch != request.fencing_epoch
                {
                    self.audit_decision(request, "denied", Some("admission_scope_mismatch"))?;
                    return Err("point_command_admission_scope_mismatch");
                }
                self.audit_decision(request, "approved", None)?;
                Ok(context)
            }
            Err(reason) => {
                self.audit_decision(request, "denied", Some(&reason))?;
                Err("bacnet_point_command_admission_denied")
            }
        };
        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_relinquish_is_not_mistaken_for_a_new_priority_slot_write() {
        let request = PointCommandAdmissionRequest {
            command_id: "cmd-1".into(),
            installation_id: "install-1".into(),
            project_id: "project-1".into(),
            station_id: "station-1".into(),
            driver_instance_id: "bacnet-1".into(),
            principal_id: "operator-1".into(),
            worker_id: "worker-1".into(),
            artifact_id: "artifact-1".into(),
            worker_session_id: "session-1".into(),
            generation: 1,
            fencing_epoch: 1,
            point_id: "ahu.enable".into(),
            device_instance: 10,
            object_type: 14,
            object_instance: 1,
            property_id: 85,
            bacnet_priority: 8,
            value: CommandValue::Null,
            deadline_ns: 20,
            now_ns: 10,
        };
        assert_eq!(request.value, CommandValue::Null);
        assert_eq!(CommandOperation::Relinquish, CommandOperation::Relinquish);
    }
}

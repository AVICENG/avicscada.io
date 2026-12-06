//! Deterministic lifecycle policy primitives for DEV308.
//!
//! This module defines the allowed state graph and identity/generation checks.
//! It does not yet spawn processes, perform IPC handshakes, or claim a Worker
//! READY. Those runtime integrations are deliberately separate follow-up work.

use serde_json::Value;
use std::collections::BTreeSet;

/// Lifecycle states used by the Supervisor state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkerLifecycleState {
    Registered,
    Starting,
    Ready,
    Degraded,
    Unresponsive,
    Stopping,
    Stopped,
    Exited,
    Backoff,
    Recovering,
    FailedLockout,
    Disabled,
    Quarantined,
}

/// A generation is monotonically increased whenever a process instance is
/// replaced. Zero is reserved as an invalid/uninitialized generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkerGeneration(u64);

impl WorkerGeneration {
    pub const INITIAL: Self = Self(1);

    /// Construct a generation; zero is rejected and cannot be represented.
    pub fn new(value: u64) -> Option<Self> {
        (value != 0).then_some(Self(value))
    }

    pub fn value(self) -> u64 {
        self.0
    }

    pub fn next(self) -> Option<Self> {
        let counter = self.0 & u32::MAX as u64;
        if counter == u32::MAX as u64 {
            return None;
        }
        self.0.checked_add(1).map(Self)
    }

    pub fn accepts(self, message_generation: Self) -> bool {
        self == message_generation
    }
}

/// Immutable process identity supplied by the trusted Driver Manager.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerIdentity {
    pub worker_id: String,
    pub driver_id: String,
    pub package_version: String,
    pub package_sha256: String,
    pub executable_sha256: String,
    pub ipc_contract_version: String,
    pub capabilities: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentityError {
    EmptyField(&'static str),
    InvalidSha256(&'static str),
    InvalidCapability,
    IdentityMismatch(&'static str),
    InvalidReadyPayload,
}

/// Runtime claims reported by a Worker over its private inherited IPC channel.
/// Artifact hashes remain trusted launch-descriptor values; the child cannot attest
/// to its own executable hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerReady {
    pub driver_id: String,
    pub package_version: String,
    pub ipc_contract_version: String,
    pub capabilities: BTreeSet<String>,
}

impl WorkerReady {
    pub fn parse(payload: &Value) -> Result<Self, IdentityError> {
        let object = payload
            .as_object()
            .ok_or(IdentityError::InvalidReadyPayload)?;
        if object.len() != 4
            || ![
                "driver_id",
                "package_version",
                "ipc_contract_version",
                "capabilities",
            ]
            .iter()
            .all(|field| object.contains_key(*field))
        {
            return Err(IdentityError::InvalidReadyPayload);
        }

        let read_string = |field: &str| -> Result<String, IdentityError> {
            let value = object
                .get(field)
                .and_then(Value::as_str)
                .ok_or(IdentityError::InvalidReadyPayload)?;
            if value.trim().is_empty() || value.len() > 128 {
                return Err(IdentityError::InvalidReadyPayload);
            }
            Ok(value.to_owned())
        };

        let values = object
            .get("capabilities")
            .and_then(Value::as_array)
            .filter(|items| !items.is_empty() && items.len() <= 128)
            .ok_or(IdentityError::InvalidReadyPayload)?;
        let mut capabilities = BTreeSet::new();
        for item in values {
            let value = item
                .as_str()
                .filter(|value| !value.trim().is_empty() && value.len() <= 128)
                .ok_or(IdentityError::InvalidReadyPayload)?;
            if !capabilities.insert(value.to_owned()) {
                return Err(IdentityError::InvalidReadyPayload);
            }
        }

        Ok(Self {
            driver_id: read_string("driver_id")?,
            package_version: read_string("package_version")?,
            ipc_contract_version: read_string("ipc_contract_version")?,
            capabilities,
        })
    }
}

impl WorkerIdentity {
    pub fn validate(&self) -> Result<(), IdentityError> {
        for (name, value) in [
            ("worker_id", self.worker_id.as_str()),
            ("driver_id", self.driver_id.as_str()),
            ("package_version", self.package_version.as_str()),
            ("ipc_contract_version", self.ipc_contract_version.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(IdentityError::EmptyField(name));
            }
        }
        validate_sha256("package_sha256", &self.package_sha256)?;
        validate_sha256("executable_sha256", &self.executable_sha256)?;
        if self
            .capabilities
            .iter()
            .any(|value| value.trim().is_empty())
        {
            return Err(IdentityError::InvalidCapability);
        }
        Ok(())
    }

    /// Verify the runtime claims against the trusted launch descriptor.
    /// Worker ID is bound to the already-validated IPC envelope scope. Package
    /// and executable hashes are validated from the trusted descriptor; they
    /// are deliberately not accepted as self-reported child-process claims.
    pub fn verify_ready(
        &self,
        envelope_worker_id: &str,
        ready: &WorkerReady,
    ) -> Result<(), IdentityError> {
        self.validate()?;
        if self.worker_id != envelope_worker_id {
            return Err(IdentityError::IdentityMismatch("worker_id"));
        }
        if self.driver_id != ready.driver_id {
            return Err(IdentityError::IdentityMismatch("driver_id"));
        }
        if self.package_version != ready.package_version {
            return Err(IdentityError::IdentityMismatch("package_version"));
        }
        if self.ipc_contract_version != ready.ipc_contract_version {
            return Err(IdentityError::IdentityMismatch("ipc_contract_version"));
        }
        if self.capabilities != ready.capabilities {
            return Err(IdentityError::IdentityMismatch("capabilities"));
        }
        Ok(())
    }

    /// READY is permitted only when every immutable identity field and the
    /// complete capability set match the verified launch descriptor.
    pub fn verify_handshake(&self, actual: &Self) -> Result<(), IdentityError> {
        self.validate()?;
        actual.validate()?;
        if self.worker_id != actual.worker_id {
            return Err(IdentityError::IdentityMismatch("worker_id"));
        }
        if self.driver_id != actual.driver_id {
            return Err(IdentityError::IdentityMismatch("driver_id"));
        }
        if self.package_version != actual.package_version {
            return Err(IdentityError::IdentityMismatch("package_version"));
        }
        if !self
            .package_sha256
            .eq_ignore_ascii_case(&actual.package_sha256)
        {
            return Err(IdentityError::IdentityMismatch("package_sha256"));
        }
        if !self
            .executable_sha256
            .eq_ignore_ascii_case(&actual.executable_sha256)
        {
            return Err(IdentityError::IdentityMismatch("executable_sha256"));
        }
        if self.ipc_contract_version != actual.ipc_contract_version {
            return Err(IdentityError::IdentityMismatch("ipc_contract_version"));
        }
        if self.capabilities != actual.capabilities {
            return Err(IdentityError::IdentityMismatch("capabilities"));
        }
        Ok(())
    }
}

fn validate_sha256(field: &'static str, value: &str) -> Result<(), IdentityError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(IdentityError::InvalidSha256(field));
    }
    Ok(())
}

/// Check one state transition. A successful process spawn is Starting, never
/// Ready; only the future verified handshake path may request Ready.
pub fn transition_allowed(from: WorkerLifecycleState, to: WorkerLifecycleState) -> bool {
    use WorkerLifecycleState::*;
    matches!(
        (from, to),
        (Registered, Starting)
            | (Registered, Disabled)
            | (Starting, Ready)
            | (Starting, Degraded)
            | (Starting, Stopping)
            | (Starting, Exited)
            | (Starting, FailedLockout)
            | (Starting, Quarantined)
            | (Ready, Degraded)
            | (Ready, Quarantined)
            | (Ready, Unresponsive)
            | (Ready, Stopping)
            | (Ready, Exited)
            | (Degraded, Ready)
            | (Degraded, Unresponsive)
            | (Degraded, Stopping)
            | (Degraded, Exited)
            | (Degraded, Quarantined)
            | (Unresponsive, Recovering)
            | (Unresponsive, Quarantined)
            | (Unresponsive, Stopping)
            | (Unresponsive, Exited)
            | (Unresponsive, FailedLockout)
            | (Recovering, Ready)
            | (Recovering, Degraded)
            | (Recovering, Backoff)
            | (Recovering, FailedLockout)
            | (Recovering, Exited)
            | (Recovering, Quarantined)
            // A protocol violation during STOP (for example a duplicate ACK)
            // is still a security fault and must be quarantinable.
            | (Stopping, Quarantined)
            | (Stopping, Stopped)
            | (Stopping, Exited)
            | (Exited, Stopping)
            | (Backoff, Stopping)
            | (FailedLockout, Stopping)
            | (Quarantined, Stopping)
            | (Stopped, Starting)
            | (Stopped, Disabled)
            | (Exited, Backoff)
            | (Exited, Recovering)
            | (Exited, FailedLockout)
            | (Backoff, Starting)
            | (Backoff, FailedLockout)
            | (Backoff, Disabled)
            | (Backoff, Quarantined)
            | (FailedLockout, Recovering)
            | (FailedLockout, Disabled)
            | (Disabled, Registered)
            | (Quarantined, Disabled)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> WorkerIdentity {
        WorkerIdentity {
            worker_id: "ahu-1".into(),
            driver_id: "bacnet-ip".into(),
            package_version: "1.2.3".into(),
            package_sha256: "a".repeat(64),
            executable_sha256: "b".repeat(64),
            ipc_contract_version: "1.0".into(),
            capabilities: ["discovery.read", "point.read"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }

    #[test]
    fn lifecycle_graph_allows_expected_happy_path_and_recovery() {
        use WorkerLifecycleState::*;
        assert!(transition_allowed(Registered, Starting));
        assert!(transition_allowed(Starting, Ready));
        assert!(transition_allowed(Ready, Degraded));
        assert!(transition_allowed(Degraded, Unresponsive));
        assert!(transition_allowed(Unresponsive, Recovering));
        assert!(transition_allowed(Recovering, Ready));
        assert!(transition_allowed(Ready, Stopping));
        assert!(transition_allowed(Stopping, Stopped));
    }

    #[test]
    fn lifecycle_graph_rejects_skipping_startup_handshake_and_invalid_edges() {
        use WorkerLifecycleState::*;
        assert!(!transition_allowed(Registered, Ready));
        assert!(!transition_allowed(Starting, Stopped));
        assert!(!transition_allowed(Disabled, Ready));
        assert!(!transition_allowed(Quarantined, Starting));
    }

    #[test]
    fn lifecycle_graph_allows_security_quarantine_from_untrusted_runtime_states() {
        use WorkerLifecycleState::*;
        assert!(transition_allowed(Starting, Quarantined));
        assert!(transition_allowed(Ready, Quarantined));
        assert!(transition_allowed(Degraded, Quarantined));
        assert!(transition_allowed(Unresponsive, Quarantined));
        assert!(transition_allowed(Recovering, Quarantined));
        assert!(transition_allowed(Backoff, Quarantined));
        assert!(transition_allowed(Stopping, Quarantined));
        assert!(transition_allowed(Quarantined, Disabled));
        assert!(!transition_allowed(Quarantined, Ready));
    }

    #[test]
    fn generation_fence_rejects_late_messages_from_previous_process() {
        let old = WorkerGeneration::INITIAL;
        let active = old.next().unwrap();
        assert!(active.accepts(active));
        assert!(!active.accepts(old));
        assert_eq!(old.value(), 1);
        assert_eq!(active.value(), 2);
        assert_eq!(WorkerGeneration::new(0), None);
    }

    #[test]
    fn generation_cannot_wrap() {
        assert_eq!(WorkerGeneration::new(u64::MAX).unwrap().next(), None);
    }

    #[test]
    fn handshake_requires_exact_immutable_identity_and_capabilities() {
        let expected = identity();
        expected.verify_handshake(&identity()).unwrap();

        let mut changed = identity();
        changed.package_version = "9.9.9".into();
        assert_eq!(
            expected.verify_handshake(&changed),
            Err(IdentityError::IdentityMismatch("package_version"))
        );

        let mut changed_capabilities = identity();
        changed_capabilities.capabilities.remove("point.read");
        assert_eq!(
            expected.verify_handshake(&changed_capabilities),
            Err(IdentityError::IdentityMismatch("capabilities"))
        );
    }

    #[test]
    fn identity_rejects_malformed_hashes_and_empty_capabilities() {
        let mut invalid_hash = identity();
        invalid_hash.package_sha256 = "not-a-sha256".into();
        assert_eq!(
            invalid_hash.validate(),
            Err(IdentityError::InvalidSha256("package_sha256"))
        );

        let mut invalid_capability = identity();
        invalid_capability.capabilities.insert(" ".into());
        assert_eq!(
            invalid_capability.validate(),
            Err(IdentityError::InvalidCapability)
        );
    }
}

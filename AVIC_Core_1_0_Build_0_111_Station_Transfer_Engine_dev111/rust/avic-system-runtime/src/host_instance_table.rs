//! DEV406 Host-owned DriverInstance table.
//!
//! The table is mutated only by the Host Control owner thread. The durable helper
//! methods commit generation/state changes through HostGenerationLedger before
//! mutating this in-memory projection. The ledger does not persist full descriptors:
//! recovery requires the trusted descriptor to be supplied and revalidated again.
//! These helpers are not production registration until wired into the owner dispatcher.
use crate::control_sync::ProcessIdentity;
use crate::driver_instance::DriverInstanceDescriptor;
use crate::host_generation_ledger::{
    GenerationLedgerError, HostGenerationLedger, LedgerInstanceKey, LedgerInstanceState,
};
use crate::worker_registry::{PreparedWorkerInstance, WorkerRegistry};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct InstanceKey {
    installation_id: String,
    project_id: String,
    station_id: String,
    driver_instance_id: String,
}

impl InstanceKey {
    fn from_descriptor(descriptor: &DriverInstanceDescriptor) -> Self {
        Self {
            installation_id: descriptor.installation_id.clone(),
            project_id: descriptor.project_id.clone(),
            station_id: descriptor.station_id.clone(),
            driver_instance_id: descriptor.driver_instance_id.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostInstanceState {
    Prepared,
    Active,
    Stopped,
    Quarantined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistrationDisposition {
    Registered,
    IdempotentReplay,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceRegistration {
    pub disposition: RegistrationDisposition,
    pub worker_id: String,
    pub artifact_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstanceTableError {
    StaleGeneration,
    SameGenerationConflict,
    PreviousGenerationNotStopped,
    InvalidStateTransition,
    UnknownInstance,
    CannotUnregisterUnlessStopped,
    DescriptorEncoding,
    InvalidManifest,
    SessionAlreadyActive,
    InvalidSessionIdentity,
    UncertainSessionCleanup,
    ManifestNotProvisioned,
}

impl std::fmt::Display for InstanceTableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Host instance table error: {self:?}")
    }
}
impl std::error::Error for InstanceTableError {}

/// In-memory projection only; full recovery requires HostGenerationLedger v3.
/// Fully signed BACnet PollList target resolved from one active Station manifest.
pub type ResolvedBacnetPollTarget = (String, String, String, String, String, Vec<Value>);

#[derive(Clone, Debug, PartialEq)]
pub struct ProvisionedManifestState {
    /// Resolver-minted identity retained across Provision → staged Start.
    pub verified_identity: crate::host_control::VerifiedStationArtifactIdentity,
    pub manifest_id: String,
    pub manifest_sha256: String,
    /// Source identity is signed Station Artifact data and must survive provisioning
    /// so the Host can install the matching OS endpoint config at staged Start.
    pub source_id: String,
    pub point_bindings: Value,
    pub point_ids: Vec<String>,
    pub fbd_input_bindings: Vec<crate::host_control::FbdInputBinding>,
    pub bacnet_port_dispatches:
        Vec<avic_engineering_core::bacnet_port_contract::BacnetPortDispatch>,
    pub bacnet_point_ports: Vec<crate::host_control::BacnetPointPortBinding>,
    pub serial_config: Option<Value>,
}

/// Ephemeral authority for one live process incarnation; never restored from ledger.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveRuntimeSession {
    pub runtime_generation: u64,
    /// Exact Station Artifact generation admitted by the active Runtime binding.
    pub generation: u64,
    pub worker_id: String,
    pub station_id: String,
    pub driver_instance_id: String,
    pub artifact_id: String,
    /// Supervisor-issued lease identity, distinct from the process session.
    pub lease_id: String,
    pub session_id: String,
    pub epoch: u64,
    pub process_identity: ProcessIdentity,
    pub data_plane_descriptor: Value,
}

impl ActiveRuntimeSession {
    pub fn worker_id(&self) -> &str {
        &self.worker_id
    }

    pub fn station_id(&self) -> &str {
        &self.station_id
    }

    pub fn driver_instance_id(&self) -> &str {
        &self.driver_instance_id
    }

    pub fn artifact_id(&self) -> &str {
        &self.artifact_id
    }

    pub fn lease_id(&self) -> &str {
        &self.lease_id
    }
}

#[derive(Clone, Debug)]
pub struct HostInstanceRecord {
    pub prepared: PreparedWorkerInstance,
    pub state: HostInstanceState,
    descriptor_digest: [u8; 32],
    // ACTIVE is forbidden until the Station Runtime-issued endpoint descriptor
    // and exact point manifest have been attached to this prepared Worker.
    data_plane_provisioned: bool,
    // Exact trusted Station Artifact identity used for the immutable provisioning.
    provisioning_manifest_sha256: Option<String>,
    pub provisioned_manifest: Option<ProvisionedManifestState>,
    pub active_session: Option<ActiveRuntimeSession>,
}

#[derive(Default)]
pub struct HostInstanceTable {
    // The highest accepted Artifact Generation survives unregister as a
    // tombstone, preventing stale registrations from resurrecting an instance.
    high_water: BTreeMap<InstanceKey, u64>,
    current: BTreeMap<InstanceKey, HostInstanceRecord>,
}

fn is_bacnet_poll_protocol(protocol: Option<&str>) -> bool {
    matches!(protocol, Some("bacnet-ip" | "bacnet-mstp"))
}

impl HostInstanceTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot the exact live sessions owned by this Host dispatcher.
    /// Returned sessions are ephemeral and are never restored from the ledger.
    pub fn active_runtime_sessions(&self) -> Vec<ActiveRuntimeSession> {
        self.current
            .values()
            .filter(|record| record.state == HostInstanceState::Active)
            .filter_map(|record| record.active_session.clone())
            .collect()
    }

    /// Resolve the exact registered Host scope for a currently ACTIVE Worker.
    /// Callers still validate the session and Supervisor binding independently.
    pub fn active_instance_scope(
        &self,
        worker_id: &str,
    ) -> Option<(String, String, String, String)> {
        self.current.iter().find_map(|(key, record)| {
            (record.state == HostInstanceState::Active
                && record.prepared.spec.id == worker_id
                && record
                    .active_session
                    .as_ref()
                    .is_some_and(|session| session.worker_id == worker_id))
            .then(|| {
                (
                    key.installation_id.clone(),
                    key.project_id.clone(),
                    key.station_id.clone(),
                    key.driver_instance_id.clone(),
                )
            })
        })
    }

    /// The caller must be the single Host Control owner thread. The API accepts
    /// only a parsed descriptor; executable and launch policy come from registry.
    pub fn register(
        &mut self,
        registry: &WorkerRegistry,
        descriptor: &DriverInstanceDescriptor,
    ) -> Result<InstanceRegistration, Box<dyn std::error::Error + Send + Sync>> {
        let prepared = registry.prepare_instance(descriptor)?;
        let digest = descriptor_digest(descriptor).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                InstanceTableError::DescriptorEncoding,
            )
        })?;
        self.insert_prepared(prepared, digest)
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
    }

    /// Durable registration path. The ledger commit is written and synced
    /// before the in-memory table is mutated. On exact replay after Host restart,
    /// the prepared trusted template is reconstructed and restored into the
    /// ledger's recovered state (normally Quarantined).
    pub fn register_durable(
        &mut self,
        registry: &WorkerRegistry,
        descriptor: &DriverInstanceDescriptor,
        ledger: &mut HostGenerationLedger,
    ) -> Result<InstanceRegistration, Box<dyn std::error::Error + Send + Sync>> {
        let prepared = registry.prepare_instance(descriptor)?;
        let digest = descriptor_digest(descriptor).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                InstanceTableError::DescriptorEncoding,
            )
        })?;
        let key = LedgerInstanceKey {
            installation_id: descriptor.installation_id.clone(),
            project_id: descriptor.project_id.clone(),
            station_id: descriptor.station_id.clone(),
            driver_instance_id: descriptor.driver_instance_id.clone(),
        };
        let is_new = ledger
            .register(key.clone(), descriptor.generation, digest)
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
        if is_new
            || self
                .current
                .contains_key(&InstanceKey::from_descriptor(descriptor))
        {
            return self
                .insert_prepared(prepared, digest)
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>);
        }
        let restored_state = ledger.state(&key).ok_or_else(|| {
            Box::new(GenerationLedgerError::UnknownInstance)
                as Box<dyn std::error::Error + Send + Sync>
        })?;
        let table_key = InstanceKey::from_descriptor(descriptor);
        let state = match restored_state {
            LedgerInstanceState::Prepared => HostInstanceState::Prepared,
            LedgerInstanceState::Active => {
                // A Host restart invalidates the in-memory Runtime binding and
                // endpoint authority. Never resurrect ACTIVE from the ledger
                // without re-establishing process identity and Data Plane ingress.
                ledger
                    .transition(&key, LedgerInstanceState::Quarantined)
                    .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
                HostInstanceState::Quarantined
            }
            LedgerInstanceState::Stopped => HostInstanceState::Stopped,
            LedgerInstanceState::Quarantined => HostInstanceState::Quarantined,
        };
        let worker_id = prepared.spec.id.clone();
        self.high_water
            .insert(table_key.clone(), descriptor.generation);
        self.current.insert(
            table_key,
            HostInstanceRecord {
                prepared,
                state,
                descriptor_digest: digest,
                data_plane_provisioned: false,
                provisioning_manifest_sha256: None,
                provisioned_manifest: None,
                active_session: None,
            },
        );
        Ok(InstanceRegistration {
            disposition: RegistrationDisposition::IdempotentReplay,
            worker_id,
            artifact_generation: descriptor.generation,
        })
    }

    /// Persist the lifecycle transition before reflecting it in memory.
    /// Call only after the caller has independently established the required
    /// process/reap evidence for the requested transition.
    pub fn transition_durable(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        next: HostInstanceState,
        ledger: &mut HostGenerationLedger,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let key = InstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        };
        let record = self
            .current
            .get(&key)
            .ok_or(InstanceTableError::UnknownInstance)?;
        if next == HostInstanceState::Active
            && (record.provisioned_manifest.is_none() || record.active_session.is_none())
        {
            return Err(Box::new(InstanceTableError::InvalidStateTransition));
        }
        if next == HostInstanceState::Stopped
            && record.state == HostInstanceState::Active
            && record.active_session.is_some()
        {
            return Err(Box::new(InstanceTableError::UncertainSessionCleanup));
        }
        let allowed = matches!(
            (record.state, next),
            (HostInstanceState::Prepared, HostInstanceState::Active)
                | (HostInstanceState::Prepared, HostInstanceState::Stopped)
                | (HostInstanceState::Active, HostInstanceState::Stopped)
                | (HostInstanceState::Stopped, HostInstanceState::Active)
                | (HostInstanceState::Stopped, HostInstanceState::Quarantined)
                | (HostInstanceState::Prepared, HostInstanceState::Quarantined)
                | (HostInstanceState::Active, HostInstanceState::Quarantined)
                | (HostInstanceState::Quarantined, HostInstanceState::Stopped)
        );
        if !allowed {
            return Err(Box::new(InstanceTableError::InvalidStateTransition));
        }
        let ledger_key = LedgerInstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        };
        let ledger_state = match next {
            HostInstanceState::Prepared => LedgerInstanceState::Prepared,
            HostInstanceState::Active => LedgerInstanceState::Active,
            HostInstanceState::Stopped => LedgerInstanceState::Stopped,
            HostInstanceState::Quarantined => LedgerInstanceState::Quarantined,
        };
        ledger
            .transition(&ledger_key, ledger_state)
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
        self.transition(
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            next,
        )
        .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
    }

    pub fn unregister_durable(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        ledger: &mut HostGenerationLedger,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let table_key = InstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        };
        if self.current.get(&table_key).map(|record| record.state)
            != Some(HostInstanceState::Stopped)
        {
            return Err(Box::new(InstanceTableError::CannotUnregisterUnlessStopped));
        }
        let key = LedgerInstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        };
        ledger
            .unregister(&key)
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
        self.unregister(installation_id, project_id, station_id, driver_instance_id)
            .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
    }

    /// Test-only insertion seam for exercising Host provisioning transactions
    /// without constructing a filesystem-backed WorkerRegistry fixture.
    #[cfg(test)]
    pub(crate) fn insert_prepared_for_test(
        &mut self,
        prepared: PreparedWorkerInstance,
        digest: [u8; 32],
    ) -> Result<InstanceRegistration, InstanceTableError> {
        self.insert_prepared(prepared, digest)
    }

    fn insert_prepared(
        &mut self,
        prepared: PreparedWorkerInstance,
        digest: [u8; 32],
    ) -> Result<InstanceRegistration, InstanceTableError> {
        let scope = &prepared.spec.expected_scope;
        let key = InstanceKey {
            installation_id: scope.installation_id.clone(),
            project_id: scope.project_id.clone(),
            station_id: scope.station_id.clone(),
            driver_instance_id: prepared.driver_instance_id.clone(),
        };
        let generation = prepared.artifact_generation;
        if let Some(existing) = self.current.get(&key) {
            let existing_generation = existing.prepared.artifact_generation;
            if generation < existing_generation {
                return Err(InstanceTableError::StaleGeneration);
            }
            if generation == existing_generation {
                if existing.descriptor_digest == digest {
                    return Ok(InstanceRegistration {
                        disposition: RegistrationDisposition::IdempotentReplay,
                        worker_id: existing.prepared.spec.id.clone(),
                        artifact_generation: existing_generation,
                    });
                }
                return Err(InstanceTableError::SameGenerationConflict);
            }
            if existing.state != HostInstanceState::Stopped {
                return Err(InstanceTableError::PreviousGenerationNotStopped);
            }
        } else if self
            .high_water
            .get(&key)
            .is_some_and(|last| generation <= *last)
        {
            return Err(InstanceTableError::StaleGeneration);
        }

        let worker_id = prepared.spec.id.clone();
        self.high_water.insert(key.clone(), generation);
        self.current.insert(
            key,
            HostInstanceRecord {
                prepared,
                state: HostInstanceState::Prepared,
                descriptor_digest: digest,
                data_plane_provisioned: false,
                provisioning_manifest_sha256: None,
                provisioned_manifest: None,
                active_session: None,
            },
        );
        Ok(InstanceRegistration {
            disposition: RegistrationDisposition::Registered,
            worker_id,
            artifact_generation: generation,
        })
    }

    /// Attach the verified manifest without creating a Runtime session.
    /// This state is in-memory only until HostGenerationLedger v3.
    pub fn attach_manifest_provisioning(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        manifest: ProvisionedManifestState,
    ) -> Result<(), InstanceTableError> {
        if manifest.manifest_id.trim().is_empty()
            || manifest.manifest_sha256.len() != 64
            || !manifest
                .manifest_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || manifest.point_ids.is_empty()
            || manifest.point_ids.len() > 4096
            || manifest.point_bindings.as_array().is_none()
            || manifest
                .serial_config
                .as_ref()
                .is_some_and(|config| !config.is_object())
        {
            return Err(InstanceTableError::InvalidManifest);
        }
        let mut ids = manifest.point_ids.clone();
        ids.sort();
        if ids.windows(2).any(|p| p[0] == p[1]) {
            return Err(InstanceTableError::InvalidManifest);
        }
        let mut binding_ids = manifest
            .point_bindings
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.get("point_id").and_then(Value::as_str).map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or(InstanceTableError::InvalidManifest)?;
        binding_ids.sort();
        if binding_ids.windows(2).any(|pair| pair[0] == pair[1])
            || binding_ids.iter().any(|id| ids.binary_search(id).is_err())
        {
            return Err(InstanceTableError::InvalidManifest);
        }
        let key = InstanceKey {
            installation_id: installation_id.into(),
            project_id: project_id.into(),
            station_id: station_id.into(),
            driver_instance_id: driver_instance_id.into(),
        };
        let record = self
            .current
            .get_mut(&key)
            .ok_or(InstanceTableError::UnknownInstance)?;
        if record.state != HostInstanceState::Prepared {
            return Err(InstanceTableError::InvalidStateTransition);
        }
        if record.provisioned_manifest.is_some() || record.active_session.is_some() {
            return Err(InstanceTableError::DescriptorEncoding);
        }
        record.provisioned_manifest = Some(manifest);
        Ok(())
    }

    /// Attach only after authenticated READY and Station Runtime ActivateBinding.
    pub fn attach_active_runtime_session(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        session: ActiveRuntimeSession,
    ) -> Result<(), InstanceTableError> {
        let key = InstanceKey {
            installation_id: installation_id.into(),
            project_id: project_id.into(),
            station_id: station_id.into(),
            driver_instance_id: driver_instance_id.into(),
        };
        let record = self
            .current
            .get_mut(&key)
            .ok_or(InstanceTableError::UnknownInstance)?;
        if !matches!(
            record.state,
            HostInstanceState::Prepared | HostInstanceState::Stopped
        ) {
            return Err(InstanceTableError::InvalidStateTransition);
        }
        if record.provisioned_manifest.is_none() {
            return Err(InstanceTableError::ManifestNotProvisioned);
        }
        if !record.data_plane_provisioned {
            return Err(InstanceTableError::DescriptorEncoding);
        }
        if record.active_session.is_some() {
            return Err(InstanceTableError::SessionAlreadyActive);
        }
        if session.runtime_generation == 0
            || session.generation != record.prepared.artifact_generation
            || session.worker_id != record.prepared.spec.id
            || session.station_id != station_id
            || session.driver_instance_id != driver_instance_id
            || session.artifact_id.trim().is_empty()
            || session.lease_id.trim().is_empty()
            || session.lease_id == session.session_id
            || session.epoch == 0
            || session.runtime_generation != session.epoch
            || session.session_id.trim().is_empty()
            || session.process_identity.validate().is_err()
            || session.data_plane_descriptor.as_object().is_none()
        {
            return Err(InstanceTableError::InvalidSessionIdentity);
        }
        record.active_session = Some(session);
        Ok(())
    }

    /// Clear session only after both Runtime revoke and OS process reap are confirmed.
    pub fn clear_active_runtime_session(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        binding_revoked: bool,
        os_reap_confirmed: bool,
    ) -> Result<(), InstanceTableError> {
        if !binding_revoked || !os_reap_confirmed {
            return Err(InstanceTableError::UncertainSessionCleanup);
        }
        let key = InstanceKey {
            installation_id: installation_id.into(),
            project_id: project_id.into(),
            station_id: station_id.into(),
            driver_instance_id: driver_instance_id.into(),
        };
        let record = self
            .current
            .get_mut(&key)
            .ok_or(InstanceTableError::UnknownInstance)?;
        if !matches!(
            record.state,
            HostInstanceState::Prepared
                | HostInstanceState::Stopped
                | HostInstanceState::Active
                | HostInstanceState::Quarantined
        ) {
            return Err(InstanceTableError::InvalidStateTransition);
        }
        // Repeated confirmed Stop/rollback is safe after a prior attempt
        // cleared the session but failed before the remaining durable cleanup.
        record.active_session = None;
        Ok(())
    }

    /// Clear the endpoint descriptor only after the exact Runtime session
    /// has been revoked and Supervisor has confirmed OS process reap. This is
    /// used for staged-start rollback and confirmed Stop before durable Stopped.
    pub fn clear_data_plane_provisioning(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        binding_revoked: bool,
        os_reap_confirmed: bool,
    ) -> Result<(), InstanceTableError> {
        if !binding_revoked || !os_reap_confirmed {
            return Err(InstanceTableError::UncertainSessionCleanup);
        }
        let key = InstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        };
        let record = self
            .current
            .get_mut(&key)
            .ok_or(InstanceTableError::UnknownInstance)?;
        if !matches!(
            record.state,
            HostInstanceState::Prepared
                | HostInstanceState::Stopped
                | HostInstanceState::Active
                | HostInstanceState::Quarantined
        ) || record.active_session.is_some()
        {
            return Err(InstanceTableError::InvalidStateTransition);
        }
        if let Some(config) = record
            .prepared
            .spec
            .initial_config
            .as_mut()
            .and_then(Value::as_object_mut)
        {
            config.remove("data_plane");
            config.remove("point_bindings");
        }
        record.data_plane_provisioned = false;
        Ok(())
    }

    /// Attach a Station Runtime-issued Data Plane descriptor while the
    /// instance is Prepared or durably Stopped. This is a Host-owned,
    /// single-threaded mutation: active or quarantined Workers can never have their endpoint,
    /// peer identity, or Station Generation rewritten in place.
    pub fn attach_data_plane_provisioning(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        descriptor: serde_json::Value,
        point_bindings: serde_json::Value,
    ) -> Result<Vec<String>, InstanceTableError> {
        let key = InstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        };
        let record = self
            .current
            .get_mut(&key)
            .ok_or(InstanceTableError::UnknownInstance)?;
        if !matches!(
            record.state,
            HostInstanceState::Prepared | HostInstanceState::Stopped
        ) {
            return Err(InstanceTableError::InvalidStateTransition);
        }
        if record.data_plane_provisioned {
            return Err(InstanceTableError::DescriptorEncoding);
        }
        let point_ids = record
            .prepared
            .inject_data_plane_provisioning(descriptor, point_bindings)
            .map_err(|_| InstanceTableError::DescriptorEncoding)?;
        record.data_plane_provisioned = true;
        Ok(point_ids)
    }

    /// Attach provisioning and bind it to the exact trusted Station Artifact digest.
    /// The digest is retained so retries cannot silently replace the manifest.
    #[allow(clippy::too_many_arguments)] // Explicit Station identity and manifest digest are the provisioning key.
    pub fn attach_data_plane_provisioning_for_manifest(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        manifest_sha256: &str,
        descriptor: serde_json::Value,
        point_bindings: serde_json::Value,
    ) -> Result<Vec<String>, InstanceTableError> {
        if manifest_sha256.len() != 64
            || !manifest_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(InstanceTableError::DescriptorEncoding);
        }
        let point_ids = self.attach_data_plane_provisioning(
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            descriptor,
            point_bindings,
        )?;
        let key = InstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        };
        let record = self
            .current
            .get_mut(&key)
            .ok_or(InstanceTableError::UnknownInstance)?;
        record.provisioning_manifest_sha256 = Some(manifest_sha256.to_owned());
        Ok(point_ids)
    }

    /// Returns Some(true) for an exact idempotent replay, Some(false) for a
    /// different manifest, and None when provisioning has no trusted digest.
    pub fn provisioning_manifest_matches(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        manifest_sha256: &str,
    ) -> Option<bool> {
        let record = self.get(installation_id, project_id, station_id, driver_instance_id)?;
        record
            .provisioning_manifest_sha256
            .as_deref()
            .or_else(|| {
                record
                    .provisioned_manifest
                    .as_ref()
                    .map(|manifest| manifest.manifest_sha256.as_str())
            })
            .map(|sha| sha == manifest_sha256)
    }

    /// True only when the endpoint descriptor has been attached to the
    /// PreparedWorkerInstance config. This is distinct from manifest Provision.
    pub fn endpoint_descriptor_attached(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
    ) -> bool {
        self.get(installation_id, project_id, station_id, driver_instance_id)
            .is_some_and(|record| record.data_plane_provisioned)
    }

    /// True when the Host has attached the live Data Plane endpoint descriptor.
    /// The signed immutable manifest may remain cached after Stop for reprovisioning.
    pub fn data_plane_provisioned(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
    ) -> bool {
        self.get(installation_id, project_id, station_id, driver_instance_id)
            .is_some_and(|record| record.data_plane_provisioned)
    }

    /// Return the Host-owned DriverInstance inventory for one exact
    /// Installation/Project/Station scope. The caller cannot broaden the
    /// scope with a wildcard; package identity comes from prepared trusted
    /// registry records and deployment identity from the attached manifest.
    pub fn station_instance_inventory(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> Result<Vec<serde_json::Value>, &'static str> {
        if installation_id.trim().is_empty()
            || project_id.trim().is_empty()
            || station_id.trim().is_empty()
        {
            return Err("invalid_station_scope");
        }
        let mut inventory = Vec::new();
        for (key, record) in &self.current {
            if key.installation_id != installation_id
                || key.project_id != project_id
                || key.station_id != station_id
            {
                continue;
            }
            if inventory.len() >= 512 {
                return Err("station_inventory_limit_exceeded");
            }
            let identity = &record.prepared.spec.expected_identity;
            let (manifest_id, manifest_sha256, point_count) =
                match record.provisioned_manifest.as_ref() {
                    Some(manifest) => (
                        Some(manifest.manifest_id.clone()),
                        Some(manifest.manifest_sha256.clone()),
                        Some(manifest.point_ids.len()),
                    ),
                    None => (None, None, None),
                };
            inventory.push(serde_json::json!({
                "installation_id": key.installation_id,
                "project_id": key.project_id,
                "station_id": key.station_id,
                "driver_instance_id": key.driver_instance_id,
                "worker_id": record.prepared.spec.id,
                "profile_id": record.prepared.profile_id,
                "artifact_generation": record.prepared.artifact_generation,
                "instance_state": match record.state {
                    HostInstanceState::Prepared => "prepared",
                    HostInstanceState::Active => "active",
                    HostInstanceState::Stopped => "stopped",
                    HostInstanceState::Quarantined => "quarantined"
                },
                "driver_id": identity.driver_id,
                "package_version": identity.package_version,
                "package_sha256": identity.package_sha256,
                "ipc_contract_version": identity.ipc_contract_version,
                "capabilities": identity.capabilities,
                "manifest_id": manifest_id,
                "manifest_sha256": manifest_sha256,
                "point_count": point_count,
                "runtime_session_attached": record.active_session.is_some()
            }));
        }
        inventory.sort_by(|a, b| {
            a.get("driver_instance_id")
                .and_then(serde_json::Value::as_str)
                .cmp(
                    &b.get("driver_instance_id")
                        .and_then(serde_json::Value::as_str),
                )
        });
        Ok(inventory)
    }

    /// Resolve one complete device-scoped PollList against exactly one ACTIVE,
    /// provisioned BACnet Station Artifact. Non-BACnet Workers are excluded before
    /// identity matching so an unrelated protocol cannot create false ambiguity.
    /// Every item is rebuilt from signed bindings; no object/property identity is
    /// accepted from the polling queue.
    pub fn resolve_bacnet_poll_target(
        &self,
        network_number: u16,
        device_instance: u64,
        point_ids: &[String],
    ) -> Result<Option<ResolvedBacnetPollTarget>, &'static str> {
        if network_number == 0
            || network_number == u16::MAX
            || device_instance > 4_194_302
            || point_ids.is_empty()
            || point_ids.len() > 128
        {
            return Err("bacnet_poll_list_invalid");
        }
        let mut unique = std::collections::BTreeSet::new();
        if point_ids
            .iter()
            .any(|point_id| point_id.trim().is_empty() || !unique.insert(point_id.as_str()))
        {
            return Err("bacnet_poll_list_point_identity_invalid");
        }

        let mut resolved = None;
        for (key, record) in &self.current {
            if record.state != HostInstanceState::Active || record.active_session.is_none() {
                continue;
            }
            let protocol_name = record
                .prepared
                .spec
                .initial_config
                .as_ref()
                .and_then(Value::as_object)
                .and_then(|config| config.get("protocol"))
                .and_then(Value::as_str);
            if !is_bacnet_poll_protocol(protocol_name) {
                continue;
            }
            let Some(manifest) = record.provisioned_manifest.as_ref() else {
                continue;
            };
            // PollList identity is (BACnet Network Number, Device Instance).
            // A valid signed Point set must never be dispatched over a port
            // that is not part of this Station Artifact's BACnet Network.
            if !manifest
                .bacnet_port_dispatches
                .iter()
                .any(|port| port.network_number == network_number)
            {
                continue;
            }
            let Some(bindings) = manifest.point_bindings.as_array() else {
                return Err("bacnet_poll_manifest_bindings_invalid");
            };
            let mut items = Vec::with_capacity(point_ids.len());
            let mut matches_all = true;
            for point_id in point_ids {
                let mut matching = bindings.iter().filter(|binding| {
                    binding.get("point_id").and_then(Value::as_str) == Some(point_id.as_str())
                });
                let Some(binding) = matching.next() else {
                    matches_all = false;
                    break;
                };
                if matching.next().is_some()
                    || binding.get("device_instance").and_then(Value::as_u64)
                        != Some(device_instance)
                {
                    matches_all = false;
                    break;
                }
                let Some(point_port) = manifest.bacnet_point_ports.iter().find(|mapping| {
                    mapping.point_id.as_str() == point_id.as_str()
                        && u64::from(mapping.device_instance) == device_instance
                }) else {
                    matches_all = false;
                    break;
                };
                if point_port.network_number != network_number
                    || !manifest.bacnet_port_dispatches.iter().any(|port| {
                        port.port_id == point_port.port_id
                            && port.network_number == point_port.network_number
                    })
                {
                    matches_all = false;
                    break;
                }
                // Niagara proxy identity includes the optional BACnet array index.
                // Keep array index 0 (array length) distinct from an unindexed
                // property (BACNET_ARRAY_ALL / u32::MAX).
                let array_index = match binding.get("array_index") {
                    None | Some(Value::Null) => u32::MAX,
                    Some(value) => value
                        .as_u64()
                        .and_then(|index| u32::try_from(index).ok())
                        .filter(|index| *index <= 4_194_303)
                        .ok_or("bacnet_poll_manifest_array_index_invalid")?,
                };
                let object_type = binding
                    .get("object_type")
                    .and_then(Value::as_u64)
                    .filter(|value| *value < 64)
                    .ok_or("bacnet_poll_manifest_object_type_invalid")?;
                let object_instance = binding
                    .get("object_instance")
                    .and_then(Value::as_u64)
                    .filter(|value| *value <= 4_194_302)
                    .ok_or("bacnet_poll_manifest_object_instance_invalid")?;
                let property_id = binding
                    .get("property_id")
                    .and_then(Value::as_u64)
                    .filter(|value| *value <= 4_194_303)
                    .ok_or("bacnet_poll_manifest_property_invalid")?;
                items.push(serde_json::json!({
                    "point_id": point_id,
                    "object_type": object_type,
                    "object_instance": object_instance,
                    "property_id": property_id,
                    "array_index": array_index
                }));
            }
            if !matches_all {
                continue;
            }
            if resolved.is_some() {
                return Err("bacnet_poll_target_ambiguous");
            }
            resolved = Some((
                key.installation_id.clone(),
                key.project_id.clone(),
                key.station_id.clone(),
                key.driver_instance_id.clone(),
                record.prepared.spec.expected_identity.driver_id.clone(),
                items,
            ));
        }
        Ok(resolved)
    }

    pub fn get(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
    ) -> Option<&HostInstanceRecord> {
        self.current.get(&InstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        })
    }

    /// Build and seal the exact Station manifest set from Host-owned,
    /// successfully provisioned records. Missing/unprovisioned/quarantined
    /// instances fail closed; callers cannot silently omit a registered Worker.
    pub fn sealed_station_manifest_set(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> Result<crate::station_manifest_set::VerifiedStationManifestSet, &'static str> {
        let records: Vec<_> = self
            .current
            .iter()
            .filter(|(key, _)| {
                key.installation_id == installation_id
                    && key.project_id == project_id
                    && key.station_id == station_id
            })
            .collect();
        if records.is_empty() {
            return Err("station_manifest_set_empty");
        }

        let mut generation = None;
        let mut set = None;
        for (key, record) in records {
            if record.state == HostInstanceState::Quarantined || !record.data_plane_provisioned {
                return Err("station_worker_manifest_not_provisioned");
            }
            if record.prepared.driver_instance_id != key.driver_instance_id
                || record.prepared.spec.expected_scope.installation_id != installation_id
                || record.prepared.spec.expected_scope.project_id != project_id
                || record.prepared.spec.expected_scope.station_id != station_id
                || record.prepared.spec.expected_scope.driver_instance_id != key.driver_instance_id
            {
                return Err("station_worker_scope_mismatch");
            }
            let manifest = record
                .provisioned_manifest
                .as_ref()
                .ok_or("station_worker_manifest_missing")?;
            if record.provisioning_manifest_sha256.as_deref()
                != Some(manifest.manifest_sha256.as_str())
            {
                return Err("station_worker_manifest_digest_mismatch");
            }
            match generation {
                Some(expected) if expected != record.prepared.artifact_generation => {
                    return Err("station_worker_generation_mismatch");
                }
                None => generation = Some(record.prepared.artifact_generation),
                _ => {}
            }

            let protocol_name = record
                .prepared
                .spec
                .initial_config
                .as_ref()
                .and_then(Value::as_object)
                .and_then(|config| config.get("protocol"))
                .and_then(Value::as_str)
                .ok_or("station_worker_protocol_missing")?;
            let protocol = match protocol_name {
                "bacnet-ip" => crate::driver_admission::DriverProtocol::BacnetIp,
                "modbus-tcp" => crate::driver_admission::DriverProtocol::ModbusTcp,
                "modbus-rtu" => crate::driver_admission::DriverProtocol::ModbusRtu,
                "mqtt" => crate::driver_admission::DriverProtocol::Mqtt,
                "opc-ua" => crate::driver_admission::DriverProtocol::OpcUa,
                "siemens-s7" => crate::driver_admission::DriverProtocol::SiemensS7,
                "knx-xknx" => crate::driver_admission::DriverProtocol::KnxXknx,
                other => crate::driver_admission::DriverProtocol::Other(other.to_owned()),
            };
            let resolved = crate::host_control::ResolvedPointManifest {
                identity: Some(crate::host_control::VerifiedStationArtifactIdentity {
                    installation_id: installation_id.to_owned(),
                    project_id: project_id.to_owned(),
                    station_id: station_id.to_owned(),
                    driver_instance_id: key.driver_instance_id.clone(),
                    artifact_id: manifest.manifest_id.clone(),
                    generation: record.prepared.artifact_generation,
                }),
                verified_manifest_sha256: Some(manifest.manifest_sha256.clone()),
                artifact_generation: record.prepared.artifact_generation,
                protocol,
                source_id: manifest.source_id.clone(),
                point_ids: manifest.point_ids.clone(),
                point_bindings: manifest.point_bindings.clone(),
                fbd_input_bindings: manifest.fbd_input_bindings.clone(),
                bacnet_port_dispatches: manifest.bacnet_port_dispatches.clone(),
                bacnet_point_ports: manifest.bacnet_point_ports.clone(),
                serial_config: manifest.serial_config.clone(),
            };
            if set.is_none() {
                set = Some(
                    crate::station_manifest_set::VerifiedStationManifestSet::new(
                        crate::station_manifest_set::StationDeploymentScope {
                            installation_id: installation_id.to_owned(),
                            project_id: project_id.to_owned(),
                            station_id: station_id.to_owned(),
                            artifact_generation: record.prepared.artifact_generation,
                        },
                    )
                    .map_err(|_| "station_manifest_set_scope_invalid")?,
                );
            }
            set.as_mut()
                .expect("set initialized above")
                .register_verified_manifest(&resolved)
                .map_err(|_| "station_worker_manifest_set_rejected")?;
        }

        let mut set = set.ok_or("station_manifest_set_empty")?;
        set.seal_deployment_identity()
            .map_err(|_| "station_manifest_set_seal_failed")?;
        Ok(set)
    }

    pub fn mark_active(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
    ) -> Result<(), InstanceTableError> {
        self.transition(
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            HostInstanceState::Active,
        )
    }

    pub fn mark_stopped(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
    ) -> Result<(), InstanceTableError> {
        self.transition(
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            HostInstanceState::Stopped,
        )
    }

    pub fn mark_quarantined(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
    ) -> Result<(), InstanceTableError> {
        self.transition(
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            HostInstanceState::Quarantined,
        )
    }

    fn transition(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
        next: HostInstanceState,
    ) -> Result<(), InstanceTableError> {
        let key = InstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        };
        let record = self
            .current
            .get_mut(&key)
            .ok_or(InstanceTableError::UnknownInstance)?;
        if next == HostInstanceState::Active
            && (record.provisioned_manifest.is_none() || record.active_session.is_none())
        {
            return Err(InstanceTableError::InvalidStateTransition);
        }
        if next == HostInstanceState::Stopped
            && record.state == HostInstanceState::Active
            && record.active_session.is_some()
        {
            return Err(InstanceTableError::UncertainSessionCleanup);
        }
        let allowed = matches!(
            (record.state, next),
            (HostInstanceState::Prepared, HostInstanceState::Active)
                | (HostInstanceState::Prepared, HostInstanceState::Stopped)
                | (HostInstanceState::Active, HostInstanceState::Stopped)
                | (HostInstanceState::Stopped, HostInstanceState::Active)
                | (HostInstanceState::Stopped, HostInstanceState::Quarantined)
                | (HostInstanceState::Prepared, HostInstanceState::Quarantined)
                | (HostInstanceState::Active, HostInstanceState::Quarantined)
                | (HostInstanceState::Quarantined, HostInstanceState::Stopped)
        );
        if !allowed {
            return Err(InstanceTableError::InvalidStateTransition);
        }
        record.state = next;
        Ok(())
    }

    /// Remove only a confirmed STOPPED record. The high-water tombstone remains.
    pub fn unregister(
        &mut self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        driver_instance_id: &str,
    ) -> Result<(), InstanceTableError> {
        let key = InstanceKey {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            driver_instance_id: driver_instance_id.to_owned(),
        };
        let record = self
            .current
            .get(&key)
            .ok_or(InstanceTableError::UnknownInstance)?;
        if record.state != HostInstanceState::Stopped {
            return Err(InstanceTableError::CannotUnregisterUnlessStopped);
        }
        self.current.remove(&key);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.current.len()
    }
    pub fn is_empty(&self) -> bool {
        self.current.is_empty()
    }
}

fn descriptor_digest(descriptor: &DriverInstanceDescriptor) -> Result<[u8; 32], serde_json::Error> {
    let canonical = serde_json::json!({
        "profile_id": descriptor.profile_id,
        "installation_id": descriptor.installation_id,
        "project_id": descriptor.project_id,
        "station_id": descriptor.station_id,
        "driver_instance_id": descriptor.driver_instance_id,
        "generation": descriptor.generation,
        "config_schema_version": descriptor.config_schema_version,
        "config": descriptor.config,
    });
    let encoded = serde_json::to_vec(&canonical)?;
    Ok(Sha256::digest(encoded).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::WorkerScope;

    #[cfg(unix)]
    fn test_data_plane_descriptor(
        worker_id: &str,
        generation: u64,
        runtime_generation: u64,
        session_id: &str,
    ) -> Value {
        assert!(runtime_generation > 0);
        assert!(!session_id.trim().is_empty());
        serde_json::json!({
            "endpoint": format!("/run/avic/station/{worker_id}.sock"),
            "expected_server_pid": std::process::id(),
            "expected_server_uid": unsafe { libc::geteuid() },
            "expected_server_gid": unsafe { libc::getegid() },
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": worker_id,
            "generation": generation,
            "runtime_generation": runtime_generation,
            "epoch": runtime_generation,
            "session_id": session_id,
        })
    }

    #[cfg(windows)]
    fn test_data_plane_descriptor(
        worker_id: &str,
        generation: u64,
        runtime_generation: u64,
        session_id: &str,
    ) -> Value {
        assert!(runtime_generation > 0);
        assert!(!session_id.trim().is_empty());
        let sid =
            crate::worker_named_pipe::current_process_sid().expect("current Runtime process SID");
        serde_json::json!({
            "endpoint": format!(r"\\.\pipe\avic-worker-{worker_id}"),
            "expected_server_pid": std::process::id(),
            "expected_server_sid": sid,
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": worker_id,
            "generation": generation,
            "runtime_generation": runtime_generation,
            "epoch": runtime_generation,
            "session_id": session_id,
        })
    }
    use crate::lifecycle::WorkerIdentity;
    use crate::{RestartPolicy, WorkerSpec};
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::time::Duration;

    fn descriptor(generation: u64, endpoint: &str) -> DriverInstanceDescriptor {
        DriverInstanceDescriptor {
            profile_id: "modbus-tcp-v1".into(),
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "instance-a".into(),
            generation,
            config_schema_version: 1,
            config: serde_json::json!({"protocol":"modbus-tcp","host":endpoint,"port":502,"unit_id":1,"timeout":2.0}),
        }
    }

    fn test_active_runtime_session(
        worker_id: &str,
        generation: u64,
        session_id: &str,
    ) -> ActiveRuntimeSession {
        ActiveRuntimeSession {
            runtime_generation: 1,
            generation,
            worker_id: worker_id.to_owned(),
            station_id: "station-a".into(),
            driver_instance_id: "instance-a".into(),
            artifact_id: format!("station-artifact-{generation}"),
            lease_id: "lease-test".into(),
            session_id: session_id.to_owned(),
            epoch: 1,
            process_identity: ProcessIdentity {
                pid: std::process::id(),
                start_token: 1,
                executable_sha256: "a".repeat(64),
            },
            data_plane_descriptor: test_data_plane_descriptor(worker_id, generation, 1, session_id),
        }
    }

    fn prepared(generation: u64) -> PreparedWorkerInstance {
        let id = format!("worker-{generation}");
        PreparedWorkerInstance {
            profile_id: "modbus-tcp-v1".into(),
            driver_instance_id: "instance-a".into(),
            artifact_generation: generation,
            spec: WorkerSpec {
                id: id.clone(),
                executable: PathBuf::from("/trusted/worker"),
                expected_executable_sha256: "a".repeat(64),
                expected_scope: WorkerScope {
                    installation_id: "install-a".into(),
                    project_id: "project-a".into(),
                    station_id: "station-a".into(),
                    driver_instance_id: "instance-a".into(),
                    worker_id: id.clone(),
                },
                expected_identity: WorkerIdentity {
                    worker_id: id,
                    driver_id: "modbus-tcp".into(),
                    package_version: "1.0.0".into(),
                    package_sha256: "b".repeat(64),
                    executable_sha256: "a".repeat(64),
                    ipc_contract_version: "1".into(),
                    capabilities: ["telemetry".to_owned()]
                        .into_iter()
                        .collect::<BTreeSet<_>>(),
                },
                args: Vec::new(),
                initial_config: Some(
                    serde_json::json!({"protocol":"modbus-tcp","host":"127.0.0.1","port":502,"unit_id":1,"timeout":2.0}),
                ),
                restart: RestartPolicy {
                    max_restarts: 1,
                    initial_backoff: Duration::from_millis(10),
                    maximum_backoff: Duration::from_millis(100),
                },
            },
        }
    }

    #[test]
    fn confirmed_stop_clears_endpoint_and_allows_new_runtime_epoch() {
        let mut table = HostInstanceTable::new();
        let descriptor = descriptor(7, "127.0.0.1");
        table
            .insert_prepared(prepared(7), descriptor_digest(&descriptor).unwrap())
            .unwrap();
        let point_bindings = serde_json::json!([{
            "unit_id": 1,
            "function": 3,
            "address": 100,
            "point_id": "ahu.supply_temp"
        }]);
        let manifest_sha256 = "c".repeat(64);
        table
            .attach_manifest_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                ProvisionedManifestState {
                    verified_identity: crate::host_control::VerifiedStationArtifactIdentity {
                        installation_id: "install-a".into(),
                        project_id: "project-a".into(),
                        station_id: "station-a".into(),
                        driver_instance_id: "instance-a".into(),
                        artifact_id: "station-artifact-7".into(),
                        generation: 7,
                    },
                    manifest_id: "station-artifact-7".into(),
                    manifest_sha256: manifest_sha256.clone(),
                    source_id: "source-a".into(),
                    point_bindings: point_bindings.clone(),
                    point_ids: vec!["ahu.supply_temp".into()],
                    fbd_input_bindings: Vec::new(),
                    bacnet_port_dispatches: Vec::new(),
                    bacnet_point_ports: Vec::new(),
                    serial_config: None,
                },
            )
            .unwrap();
        table
            .attach_data_plane_provisioning_for_manifest(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                &manifest_sha256,
                test_data_plane_descriptor("worker-7", 7, 1, "session-first"),
                point_bindings.clone(),
            )
            .unwrap();
        table
            .attach_active_runtime_session(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                test_active_runtime_session("worker-7", 7, "session-first"),
            )
            .unwrap();
        table
            .transition(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                HostInstanceState::Active,
            )
            .unwrap();

        table
            .clear_active_runtime_session(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                true,
                true,
            )
            .unwrap();
        table
            .clear_data_plane_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                true,
                true,
            )
            .unwrap();
        table
            .transition(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                HostInstanceState::Stopped,
            )
            .unwrap();
        assert!(!table.data_plane_provisioned("install-a", "project-a", "station-a", "instance-a"));
        assert!(!table.endpoint_descriptor_attached(
            "install-a",
            "project-a",
            "station-a",
            "instance-a"
        ));

        table
            .attach_data_plane_provisioning_for_manifest(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                &manifest_sha256,
                test_data_plane_descriptor("worker-7", 7, 2, "session-second"),
                point_bindings.clone(),
            )
            .unwrap();
        let mut next_session = test_active_runtime_session("worker-7", 7, "session-second");
        next_session.runtime_generation = 2;
        next_session.epoch = 2;
        next_session.data_plane_descriptor =
            test_data_plane_descriptor("worker-7", 7, 2, "session-second");
        table
            .attach_active_runtime_session(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                next_session,
            )
            .unwrap();
        // A staged restart can fail after attaching the new Runtime session
        // but before ACTIVE is durably committed. Its exact-session rollback
        // must be able to clear the descriptor while the table is still STOPPED.
        table
            .clear_active_runtime_session(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                true,
                true,
            )
            .unwrap();
        table
            .clear_data_plane_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                true,
                true,
            )
            .unwrap();
        assert_eq!(
            table
                .get("install-a", "project-a", "station-a", "instance-a")
                .unwrap()
                .state,
            HostInstanceState::Stopped
        );

        table
            .attach_data_plane_provisioning_for_manifest(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                &manifest_sha256,
                test_data_plane_descriptor("worker-7", 7, 3, "session-third"),
                point_bindings.clone(),
            )
            .unwrap();
        let mut final_session = test_active_runtime_session("worker-7", 7, "session-third");
        final_session.runtime_generation = 3;
        final_session.epoch = 3;
        final_session.data_plane_descriptor =
            test_data_plane_descriptor("worker-7", 7, 3, "session-third");
        table
            .attach_active_runtime_session(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                final_session,
            )
            .unwrap();
        table
            .transition(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                HostInstanceState::Active,
            )
            .unwrap();
        assert_eq!(
            table
                .get("install-a", "project-a", "station-a", "instance-a")
                .unwrap()
                .state,
            HostInstanceState::Active
        );
    }

    #[test]
    fn confirmed_stop_cleanup_is_idempotent_after_partial_quarantine() {
        let mut table = HostInstanceTable::new();
        let descriptor = descriptor(7, "127.0.0.1");
        table
            .insert_prepared(prepared(7), descriptor_digest(&descriptor).unwrap())
            .unwrap();
        let record = table.current.values_mut().next().unwrap();
        record.state = HostInstanceState::Active;
        record.data_plane_provisioned = true;
        record.active_session = Some(test_active_runtime_session("worker-7", 7, "session-stop-7"));
        record.prepared.spec.initial_config = Some(serde_json::json!({
            "protocol": "bacnet-ip",
            "data_plane": {"endpoint": "/run/worker-7.sock"},
            "point_bindings": {"AI:1": "plant.room.temp"}
        }));

        table
            .clear_active_runtime_session(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                true,
                true,
            )
            .unwrap();
        table
            .clear_active_runtime_session(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                true,
                true,
            )
            .unwrap();

        table.current.values_mut().next().unwrap().state = HostInstanceState::Quarantined;
        table
            .clear_data_plane_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                true,
                true,
            )
            .unwrap();
        table
            .clear_data_plane_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                true,
                true,
            )
            .unwrap();

        let record = table.current.values().next().unwrap();
        assert!(record.active_session.is_none());
        assert!(!record.data_plane_provisioned);
        let config = record.prepared.spec.initial_config.as_ref().unwrap();
        assert!(config.get("data_plane").is_none());
        assert!(config.get("point_bindings").is_none());
        assert_eq!(record.state, HostInstanceState::Quarantined);
    }

    #[test]
    fn host_table_refuses_to_seal_when_any_registered_worker_is_unprovisioned() {
        let mut table = HostInstanceTable::new();
        let descriptor = descriptor(7, "127.0.0.1");
        table
            .insert_prepared(prepared(7), descriptor_digest(&descriptor).unwrap())
            .unwrap();
        assert!(matches!(
            table.sealed_station_manifest_set("install-a", "project-a", "station-a"),
            Err("station_worker_manifest_not_provisioned")
        ));
    }

    #[test]
    fn host_table_builds_sealed_station_manifest_set_from_verified_provisioning() {
        let mut table = HostInstanceTable::new();
        let descriptor = descriptor(7, "127.0.0.1");
        table
            .insert_prepared(prepared(7), descriptor_digest(&descriptor).unwrap())
            .unwrap();
        let worker_id = "worker-7";
        let session_id = "host-instance-table-sealed-set";
        let point_bindings = serde_json::json!([{
            "unit_id": 1,
            "function": 3,
            "address": 100,
            "point_id": "ahu.supply_temp"
        }]);
        table
            .attach_manifest_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                ProvisionedManifestState {
                    verified_identity: crate::host_control::VerifiedStationArtifactIdentity {
                        installation_id: "install-a".into(),
                        project_id: "project-a".into(),
                        station_id: "station-a".into(),
                        driver_instance_id: "instance-a".into(),
                        artifact_id: "station-artifact-7".into(),
                        generation: 7,
                    },
                    manifest_id: "station-artifact-7".into(),
                    manifest_sha256: "c".repeat(64),
                    source_id: "source-a".into(),
                    point_bindings: point_bindings.clone(),
                    point_ids: vec!["ahu.supply_temp".into()],
                    fbd_input_bindings: Vec::new(),
                    bacnet_port_dispatches: Vec::new(),
                    bacnet_point_ports: Vec::new(),
                    serial_config: None,
                },
            )
            .unwrap();
        table
            .attach_data_plane_provisioning_for_manifest(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                &"c".repeat(64),
                test_data_plane_descriptor(worker_id, 7, 1, session_id),
                point_bindings,
            )
            .unwrap();

        let set = table
            .sealed_station_manifest_set("install-a", "project-a", "station-a")
            .unwrap();
        let identity = set.deployment_identity().unwrap();
        assert_eq!(identity.generation(), 7);
        assert_eq!(identity.manifest_count(), 1);
        assert_eq!(identity.point_count(), 1);
        assert_eq!(
            set.point_source("ahu.supply_temp").unwrap().source_id,
            "source-a"
        );
    }

    #[test]
    fn exact_replay_is_idempotent_but_changed_same_generation_conflicts() {
        let mut table = HostInstanceTable::new();
        let first = descriptor(7, "127.0.0.1");
        let digest = descriptor_digest(&first).unwrap();
        let result = table.insert_prepared(prepared(7), digest).unwrap();
        assert_eq!(result.disposition, RegistrationDisposition::Registered);
        let replay = table.insert_prepared(prepared(7), digest).unwrap();
        assert_eq!(
            replay.disposition,
            RegistrationDisposition::IdempotentReplay
        );
        let changed = descriptor_digest(&descriptor(7, "10.0.0.5")).unwrap();
        assert_eq!(
            table.insert_prepared(prepared(7), changed),
            Err(InstanceTableError::SameGenerationConflict)
        );
    }

    #[test]
    fn stale_generation_is_rejected_and_higher_generation_requires_stopped() {
        let mut table = HostInstanceTable::new();
        let seven = descriptor(7, "127.0.0.1");
        table
            .insert_prepared(prepared(7), descriptor_digest(&seven).unwrap())
            .unwrap();
        let six = descriptor(6, "127.0.0.1");
        assert_eq!(
            table.insert_prepared(prepared(6), descriptor_digest(&six).unwrap()),
            Err(InstanceTableError::StaleGeneration)
        );
        let eight = descriptor(8, "127.0.0.1");
        assert_eq!(
            table.insert_prepared(prepared(8), descriptor_digest(&eight).unwrap()),
            Err(InstanceTableError::PreviousGenerationNotStopped)
        );
        table
            .mark_stopped("install-a", "project-a", "station-a", "instance-a")
            .unwrap();
        table
            .insert_prepared(prepared(8), descriptor_digest(&eight).unwrap())
            .unwrap();
        assert_eq!(
            table
                .get("install-a", "project-a", "station-a", "instance-a")
                .unwrap()
                .state,
            HostInstanceState::Prepared
        );
    }

    #[test]
    fn data_plane_descriptor_can_only_be_attached_once_while_prepared() {
        let mut table = HostInstanceTable::new();
        let descriptor = descriptor(7, "127.0.0.1");
        table
            .insert_prepared(prepared(7), descriptor_digest(&descriptor).unwrap())
            .unwrap();

        let worker_id = "worker-7";
        let session_id = "host-instance-table-worker-7-session";
        let data_plane = test_data_plane_descriptor(worker_id, 42, 1, session_id);
        let point_bindings = serde_json::json!([{
            "unit_id": 1,
            "function": 3,
            "address": 100,
            "point_id": "ahu.supply_temp"
        }]);
        table
            .attach_manifest_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                ProvisionedManifestState {
                    verified_identity: crate::host_control::VerifiedStationArtifactIdentity {
                        installation_id: "install-a".into(),
                        project_id: "project-a".into(),
                        station_id: "station-a".into(),
                        driver_instance_id: "instance-a".into(),
                        artifact_id: "station-artifact-7".into(),
                        generation: 7,
                    },
                    manifest_id: "station-artifact-7".into(),
                    manifest_sha256: "c".repeat(64),
                    source_id: "source-a".into(),
                    point_bindings: point_bindings.clone(),
                    point_ids: vec![
                        "ahu.supply_temp".into(),
                        "ahu.schedule_day_2".into(),
                        "ahu.schedule_array_length".into(),
                    ],
                    fbd_input_bindings: Vec::new(),
                    bacnet_port_dispatches: Vec::new(),
                    bacnet_point_ports: Vec::new(),
                    serial_config: None,
                },
            )
            .unwrap();
        let point_ids = table
            .attach_data_plane_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                data_plane.clone(),
                point_bindings.clone(),
            )
            .unwrap();
        assert_eq!(point_ids, vec!["ahu.supply_temp"]);
        let prepared = &table
            .get("install-a", "project-a", "station-a", "instance-a")
            .unwrap()
            .prepared;
        assert_eq!(
            prepared.spec.initial_config.as_ref().unwrap()["data_plane"]["generation"],
            42
        );
        assert_eq!(
            table.attach_data_plane_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                data_plane.clone(),
                point_bindings.clone(),
            ),
            Err(InstanceTableError::DescriptorEncoding),
            "a descriptor cannot be replaced or attached twice"
        );
        table
            .attach_active_runtime_session(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                test_active_runtime_session(worker_id, 7, session_id),
            )
            .unwrap();
        table
            .mark_active("install-a", "project-a", "station-a", "instance-a")
            .unwrap();
        assert_eq!(
            table.attach_data_plane_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                data_plane,
                point_bindings,
            ),
            Err(InstanceTableError::InvalidStateTransition),
            "an active Worker cannot have its Data Plane authority rewritten"
        );
    }

    #[test]
    fn manifest_provisioning_replay_is_idempotent_and_conflicts_on_digest_change() {
        let mut table = HostInstanceTable::new();
        let descriptor = descriptor(7, "127.0.0.1");
        table
            .insert_prepared(prepared(7), descriptor_digest(&descriptor).unwrap())
            .unwrap();
        let endpoint =
            test_data_plane_descriptor("worker-7", 7, 1, "host-instance-table-manifest-session");
        let bindings = serde_json::json!([{
            "unit_id": 1, "function": 3, "address": 10, "point_id": "holding.10"
        }]);
        let digest = "a".repeat(64);
        table
            .attach_data_plane_provisioning_for_manifest(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                &digest,
                endpoint,
                bindings,
            )
            .unwrap();
        assert_eq!(
            table.provisioning_manifest_matches(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                &digest
            ),
            Some(true)
        );
        assert_eq!(
            table.provisioning_manifest_matches(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                &"b".repeat(64)
            ),
            Some(false)
        );
    }

    #[test]
    fn project_id_is_part_of_instance_identity_and_generation_scope() {
        let mut table = HostInstanceTable::new();
        let project_a = descriptor(7, "127.0.0.1");
        let digest_a = descriptor_digest(&project_a).unwrap();
        let mut worker_a = prepared(7);
        worker_a.spec.expected_scope.project_id = "project-a".into();
        worker_a.spec.id = "worker-project-a".into();
        worker_a.spec.expected_scope.worker_id = worker_a.spec.id.clone();
        worker_a.spec.expected_identity.worker_id = worker_a.spec.id.clone();
        table.insert_prepared(worker_a, digest_a).unwrap();

        let mut project_b = project_a.clone();
        project_b.project_id = "project-b".into();
        let digest_b = descriptor_digest(&project_b).unwrap();
        let mut worker_b = prepared(7);
        worker_b.spec.expected_scope.project_id = "project-b".into();
        worker_b.spec.id = "worker-project-b".into();
        worker_b.spec.expected_scope.worker_id = worker_b.spec.id.clone();
        worker_b.spec.expected_identity.worker_id = worker_b.spec.id.clone();

        let registered = table.insert_prepared(worker_b, digest_b).unwrap();
        assert_eq!(registered.disposition, RegistrationDisposition::Registered);
        assert_eq!(table.len(), 2);
        assert_eq!(
            table
                .get("install-a", "project-a", "station-a", "instance-a")
                .unwrap()
                .prepared
                .spec
                .id,
            "worker-project-a"
        );
        assert_eq!(
            table
                .get("install-a", "project-b", "station-a", "instance-a")
                .unwrap()
                .prepared
                .spec
                .id,
            "worker-project-b"
        );
        assert_eq!(
            table.mark_stopped("install-a", "project-a", "station-a", "instance-a"),
            Ok(())
        );
        assert_eq!(
            table
                .get("install-a", "project-b", "station-a", "instance-a")
                .unwrap()
                .state,
            HostInstanceState::Prepared,
            "transition in project A must not mutate project B"
        );
    }

    #[test]
    fn durable_activation_without_data_plane_provisioning_is_rejected_before_ledger_commit() {
        let path = crate::host_generation_ledger::test_ledger_path("host-generation-gate");
        let descriptor = descriptor(19, "127.0.0.1");
        let digest = descriptor_digest(&descriptor).unwrap();
        let key = LedgerInstanceKey {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "instance-a".into(),
        };

        let mut ledger = HostGenerationLedger::open(&path).unwrap();
        assert!(ledger.register(key.clone(), 19, digest).unwrap());
        let mut table = HostInstanceTable::new();
        table.insert_prepared(prepared(19), digest).unwrap();

        let activation = table.transition_durable(
            "install-a",
            "project-a",
            "station-a",
            "instance-a",
            HostInstanceState::Active,
            &mut ledger,
        );
        assert!(matches!(
            activation,
            Err(error)
                if error.downcast_ref::<InstanceTableError>()
                    == Some(&InstanceTableError::InvalidStateTransition)
        ));
        assert_eq!(
            table
                .get("install-a", "project-a", "station-a", "instance-a")
                .unwrap()
                .state,
            HostInstanceState::Prepared
        );
        assert_eq!(ledger.state(&key), Some(LedgerInstanceState::Prepared));
        drop(ledger);
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn durable_lifecycle_commits_before_table_transition_and_preserves_tombstone() {
        let path = crate::host_generation_ledger::test_ledger_path("host-generation-table");
        let descriptor = descriptor(12, "127.0.0.1");
        let digest = descriptor_digest(&descriptor).unwrap();
        let key = LedgerInstanceKey {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: "instance-a".into(),
        };

        {
            let mut ledger = HostGenerationLedger::open(&path).unwrap();
            assert!(ledger.register(key.clone(), 12, digest).unwrap());
            let mut table = HostInstanceTable::new();
            table.insert_prepared(prepared(12), digest).unwrap();
            let worker_id = "worker-12";
            let session_id = "host-instance-table-worker-12-session";
            let point_bindings = serde_json::json!([{
                "unit_id": 1,
                "function": 3,
                "address": 100,
                "point_id": "ahu.supply_temp"
            }]);
            table
                .attach_manifest_provisioning(
                    "install-a",
                    "project-a",
                    "station-a",
                    "instance-a",
                    ProvisionedManifestState {
                        verified_identity: crate::host_control::VerifiedStationArtifactIdentity {
                            installation_id: "install-a".into(),
                            project_id: "project-a".into(),
                            station_id: "station-a".into(),
                            driver_instance_id: "instance-a".into(),
                            artifact_id: "station-artifact-12".into(),
                            generation: 12,
                        },
                        manifest_id: "station-artifact-12".into(),
                        manifest_sha256: "d".repeat(64),
                        source_id: "source-a".into(),
                        point_bindings: point_bindings.clone(),
                        point_ids: vec![
                            "ahu.supply_temp".into(),
                            "ahu.schedule_day_2".into(),
                            "ahu.invalid_array_index_zero".into(),
                            "ahu.invalid_array_index_sentinel".into(),
                        ],
                        fbd_input_bindings: Vec::new(),
                        bacnet_port_dispatches: Vec::new(),
                        bacnet_point_ports: Vec::new(),
                        serial_config: None,
                    },
                )
                .unwrap();
            table
                .attach_data_plane_provisioning(
                    "install-a",
                    "project-a",
                    "station-a",
                    "instance-a",
                    test_data_plane_descriptor(worker_id, 12, 1, session_id),
                    point_bindings,
                )
                .unwrap();
            table
                .attach_active_runtime_session(
                    "install-a",
                    "project-a",
                    "station-a",
                    "instance-a",
                    test_active_runtime_session(worker_id, 12, session_id),
                )
                .unwrap();

            table
                .transition_durable(
                    "install-a",
                    "project-a",
                    "station-a",
                    "instance-a",
                    HostInstanceState::Active,
                    &mut ledger,
                )
                .unwrap();
            assert_eq!(
                table
                    .get("install-a", "project-a", "station-a", "instance-a")
                    .unwrap()
                    .state,
                HostInstanceState::Active
            );
            assert_eq!(ledger.state(&key), Some(LedgerInstanceState::Active));

            table
                .clear_active_runtime_session(
                    "install-a",
                    "project-a",
                    "station-a",
                    "instance-a",
                    true,
                    true,
                )
                .unwrap();
            table
                .transition_durable(
                    "install-a",
                    "project-a",
                    "station-a",
                    "instance-a",
                    HostInstanceState::Stopped,
                    &mut ledger,
                )
                .unwrap();
            table
                .unregister_durable(
                    "install-a",
                    "project-a",
                    "station-a",
                    "instance-a",
                    &mut ledger,
                )
                .unwrap();

            assert!(table.is_empty());
            assert_eq!(ledger.high_water_generation(&key), Some(12));
            assert_eq!(ledger.state(&key), None);
        }

        {
            let ledger = HostGenerationLedger::open(&path).unwrap();
            assert_eq!(ledger.high_water_generation(&key), Some(12));
            assert_eq!(ledger.state(&key), None);
        }
        crate::host_generation_ledger::remove_test_ledger(&path);
    }

    #[test]
    fn unregister_retains_generation_tombstone_and_quarantine_cannot_be_removed() {
        let mut table = HostInstanceTable::new();
        let seven = descriptor(7, "127.0.0.1");
        table
            .insert_prepared(prepared(7), descriptor_digest(&seven).unwrap())
            .unwrap();
        assert_eq!(
            table.unregister("install-a", "project-a", "station-a", "instance-a"),
            Err(InstanceTableError::CannotUnregisterUnlessStopped)
        );
        table
            .mark_quarantined("install-a", "project-a", "station-a", "instance-a")
            .unwrap();
        assert_eq!(
            table.unregister("install-a", "project-a", "station-a", "instance-a"),
            Err(InstanceTableError::CannotUnregisterUnlessStopped)
        );
        table
            .mark_stopped("install-a", "project-a", "station-a", "instance-a")
            .unwrap();
        table
            .unregister("install-a", "project-a", "station-a", "instance-a")
            .unwrap();
        assert_eq!(
            table.insert_prepared(prepared(7), descriptor_digest(&seven).unwrap()),
            Err(InstanceTableError::StaleGeneration)
        );
        assert!(table.is_empty());
    }

    #[test]
    fn bacnet_poll_target_uses_only_one_active_signed_device_binding() {
        let mut table = HostInstanceTable::new();
        let descriptor = descriptor(12, "127.0.0.1");
        let mut worker = prepared(12);
        worker.profile_id = "bacnet-ip-v1".into();
        worker.spec.expected_identity.driver_id = "bacnet-ip".into();
        worker.spec.initial_config = Some(serde_json::json!({
            "protocol": "bacnet-ip",
            "host": "127.0.0.1",
            "port": 47808,
            "device_instance": 1001
        }));
        table
            .insert_prepared(worker, descriptor_digest(&descriptor).unwrap())
            .unwrap();
        let point_bindings = serde_json::json!([
            {
                "point_id": "ahu.supply_temp",
                "device_instance": 1001,
                "object_type": 0,
                "object_instance": 7,
                "property_id": 85
            },
            {
                "point_id": "ahu.schedule_day_2",
                "device_instance": 1001,
                "object_type": 17,
                "object_instance": 4,
                "property_id": 123,
                "array_index": 2
            },
            {
                "point_id": "ahu.invalid_array_index_zero",
                "device_instance": 1001,
                "object_type": 17,
                "object_instance": 4,
                "property_id": 123,
                "array_index": 0
            },
            {
                "point_id": "ahu.invalid_array_index_sentinel",
                "device_instance": 1001,
                "object_type": 17,
                "object_instance": 4,
                "property_id": 123,
                "array_index": u32::MAX
            }
        ]);
        let session_id = "bacnet-poll-session-12";
        table
            .attach_manifest_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                ProvisionedManifestState {
                    verified_identity: crate::host_control::VerifiedStationArtifactIdentity {
                        installation_id: "install-a".into(),
                        project_id: "project-a".into(),
                        station_id: "station-a".into(),
                        driver_instance_id: "instance-a".into(),
                        artifact_id: "station-artifact-12".into(),
                        generation: 12,
                    },
                    manifest_id: "station-artifact-12".into(),
                    manifest_sha256: "d".repeat(64),
                    source_id: "bacnet-source".into(),
                    point_bindings: point_bindings.clone(),
                    point_ids: vec![
                        "ahu.supply_temp".into(),
                        "ahu.schedule_day_2".into(),
                        "ahu.invalid_array_index_zero".into(),
                        "ahu.invalid_array_index_sentinel".into(),
                    ],
                    fbd_input_bindings: Vec::new(),
                    bacnet_port_dispatches: vec![
                        avic_engineering_core::bacnet_port_contract::BacnetPortDispatch {
                            network_id: "network-a".into(),
                            port_id: "ip/uplink".into(),
                            network_number: 100,
                            transport: avic_engineering_core::bacnet_port_contract::BacnetPortTransport::Ip,
                            mstp: None,
                            backend: avic_engineering_core::bacnet_port_contract::BacnetPortWorkerBackend::BacnetCWorker,
                        },
                    ],
                    bacnet_point_ports: vec![
                        crate::host_control::BacnetPointPortBinding {
                            point_id: "ahu.supply_temp".into(),
                            device_instance: 1001,
                            port_id: "ip/uplink".into(),
                            network_number: 100,
                        },
                        crate::host_control::BacnetPointPortBinding {
                            point_id: "ahu.schedule_day_2".into(),
                            device_instance: 1001,
                            port_id: "ip/uplink".into(),
                            network_number: 100,
                        },
                        crate::host_control::BacnetPointPortBinding {
                            point_id: "ahu.invalid_array_index_zero".into(),
                            device_instance: 1001,
                            port_id: "ip/uplink".into(),
                            network_number: 100,
                        },
                        crate::host_control::BacnetPointPortBinding {
                            point_id: "ahu.invalid_array_index_sentinel".into(),
                            device_instance: 1001,
                            port_id: "ip/uplink".into(),
                            network_number: 100,
                        },
                    ],
                    serial_config: None,
                },
            )
            .unwrap();
        table
            .attach_data_plane_provisioning(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                test_data_plane_descriptor("worker-12", 12, 1, session_id),
                point_bindings,
            )
            .unwrap();
        table
            .attach_active_runtime_session(
                "install-a",
                "project-a",
                "station-a",
                "instance-a",
                test_active_runtime_session("worker-12", 12, session_id),
            )
            .unwrap();
        table
            .mark_active("install-a", "project-a", "station-a", "instance-a")
            .unwrap();

        let resolved = table
            .resolve_bacnet_poll_target(
                100,
                1001,
                &[
                    "ahu.supply_temp".to_owned(),
                    "ahu.schedule_day_2".to_owned(),
                ],
            )
            .unwrap()
            .expect("active signed BACnet target");
        assert_eq!(resolved.0, "install-a");
        assert_eq!(resolved.1, "project-a");
        assert_eq!(resolved.2, "station-a");
        assert_eq!(resolved.3, "instance-a");
        assert_eq!(resolved.4, "bacnet-ip");
        assert_eq!(
            resolved.5,
            vec![
                serde_json::json!({
                    "point_id": "ahu.supply_temp",
                    "object_type": 0,
                    "object_instance": 7,
                    "property_id": 85,
                    "array_index": u32::MAX
                }),
                serde_json::json!({
                    "point_id": "ahu.schedule_day_2",
                    "object_type": 17,
                    "object_instance": 4,
                    "property_id": 123,
                    "array_index": 2
                }),
            ]
        );
        assert!(table
            .resolve_bacnet_poll_target(100, 1002, &["ahu.supply_temp".to_owned()])
            .unwrap()
            .is_none());
        assert!(
            table
                .resolve_bacnet_poll_target(200, 1001, &["ahu.supply_temp".to_owned()])
                .unwrap()
                .is_none(),
            "a configured Device must not be polled on an unconfigured BACnet network"
        );
        assert_eq!(
            table.resolve_bacnet_poll_target(
                100,
                1001,
                &["ahu.supply_temp".to_owned(), "foreign.point".to_owned()]
            ),
            Ok(None)
        );
        let array_length = table
            .resolve_bacnet_poll_target(
                100,
                1001,
                &["ahu.invalid_array_index_zero".to_owned()],
            )
            .unwrap()
            .expect("BACnet array index zero is the valid array-length read");
        assert_eq!(
            array_length.5,
            vec![serde_json::json!({
                "point_id": "ahu.invalid_array_index_zero",
                "object_type": 17,
                "object_instance": 4,
                "property_id": 123,
                "array_index": 0
            })]
        );
        assert_eq!(
            table.resolve_bacnet_poll_target(
                100,
                1001,
                &["ahu.invalid_array_index_sentinel".to_owned()]
            ),
            Err("bacnet_poll_manifest_array_index_invalid")
        );
    }

    #[test]
    fn bacnet_poll_protocol_filter_excludes_other_driver_families() {
        assert!(is_bacnet_poll_protocol(Some("bacnet-ip")));
        assert!(is_bacnet_poll_protocol(Some("bacnet-mstp")));
        assert!(!is_bacnet_poll_protocol(Some("modbus-tcp")));
        assert!(!is_bacnet_poll_protocol(Some("mqtt")));
        assert!(!is_bacnet_poll_protocol(None));
    }
}

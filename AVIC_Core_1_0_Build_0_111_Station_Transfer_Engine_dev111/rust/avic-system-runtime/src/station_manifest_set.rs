//! Station-wide aggregation of individually verified Worker Manifests.
//!
//! A Station deployment may contain multiple immutable Worker Manifests. This
//! registry binds them to one Installation/Project/Station/Artifact Generation
//! and rejects mixed scope, mixed generation, duplicate Worker ownership, and
//! duplicate Point IDs. Inputs MUST originate from TrustedManifestResolver;
//! this module does not perform signature verification itself.

use crate::driver_admission::DriverProtocol;
use crate::host_control::{
    BacnetPointPortBinding, ResolvedPointManifest, VerifiedStationArtifactIdentity,
};
use crate::station_control_service::{
    StationDataPlaneError, StationPointSnapshotBatch, StationRuntimeControlClient,
    MAX_POINT_SNAPSHOT_PAGE,
};
use crate::station_deployment_envelope::SignedStationDeploymentEnvelope;
use crate::station_deployment_identity::StationDeploymentIdentity;
use crate::station_runtime::{PointValue, StationRuntimeState};
use avic_engineering_core::bacnet_port_contract::BacnetPortDispatch;
use ed25519_dalek::VerifyingKey;
use std::collections::BTreeMap;
use std::time::Duration;

/// Aligned with the default per-Station Worker ingress admission budget.
pub const MAX_STATION_WORKER_MANIFESTS: usize = 64;
/// 64 admitted Workers × the existing 4,096 Point IDs per Worker Manifest.
pub const MAX_STATION_POINT_BINDINGS: usize = 262_144;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationDeploymentScope {
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub artifact_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationManifestRecord {
    pub driver_instance_id: String,
    pub manifest_id: String,
    pub source_id: String,
    pub point_ids: Vec<String>,
    pub manifest_sha256: Option<String>,
    pub protocol: DriverProtocol,
    pub bacnet_port_dispatches: Vec<BacnetPortDispatch>,
    pub bacnet_point_ports: Vec<BacnetPointPortBinding>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationPointSource {
    pub point_id: String,
    pub driver_instance_id: String,
    pub manifest_id: String,
    pub source_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationManifestSetError {
    InvalidScope,
    MissingVerifiedIdentity,
    IdentityMismatch,
    GenerationMismatch,
    InvalidManifest,
    DuplicateDriverInstance,
    DuplicateManifest,
    DuplicatePoint(String),
    InvalidManifestDigest,
    ManifestDigestMissing,
    AlreadySealed,
    NotSealed,
    StationWorkerLimitExceeded,
    StationPointLimitExceeded,
    DeploymentSignatureInvalid,
    DeploymentEnvelopeMismatch,
    StationArtifactIdInvalid,
}

#[derive(Clone, Debug)]
pub struct VerifiedStationManifestSet {
    scope: StationDeploymentScope,
    manifests: BTreeMap<String, StationManifestRecord>,
    points: BTreeMap<String, StationPointSource>,
    deployment_identity: Option<StationDeploymentIdentity>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StationPointContextEntry {
    pub point_id: String,
    pub driver_instance_id: String,
    pub manifest_id: String,
    pub source_id: String,
    /// None means the Runtime had no value for this catalogued point.
    /// Quality and timestamps remain inside PointValue and are never normalized.
    pub value: Option<PointValue>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StationPointContextSnapshot {
    pub station_id: String,
    pub generation: u64,
    pub runtime_state: StationRuntimeState,
    pub deployment_identity: StationDeploymentIdentity,
    pub points: Vec<StationPointContextEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationPointContextError {
    InvalidSelection,
    UnknownPoint(String),
    DataPlane(StationDataPlaneError),
    SnapshotIdentityMismatch,
    SnapshotPointMismatch,
    PointSourceMismatch(String),
    PointGenerationMismatch(String),
    NotSealed,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
        })
}

impl VerifiedStationManifestSet {
    pub fn new(scope: StationDeploymentScope) -> Result<Self, StationManifestSetError> {
        if !valid_id(&scope.installation_id)
            || !valid_id(&scope.project_id)
            || !valid_id(&scope.station_id)
            || scope.artifact_generation == 0
        {
            return Err(StationManifestSetError::InvalidScope);
        }
        Ok(Self {
            scope,
            manifests: BTreeMap::new(),
            points: BTreeMap::new(),
            deployment_identity: None,
        })
    }

    /// Add one resolver-produced Manifest atomically. No partial records are
    /// inserted if any identity, generation, or point uniqueness check fails.
    pub fn register_verified_manifest(
        &mut self,
        resolved: &ResolvedPointManifest,
    ) -> Result<(), StationManifestSetError> {
        let manifest_sha256 = resolved.verified_manifest_sha256.clone();
        if manifest_sha256.as_ref().is_some_and(|digest| {
            digest.len() != 64
                || !digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        }) {
            return Err(StationManifestSetError::InvalidManifestDigest);
        }
        self.register_verified_manifest_inner(resolved, manifest_sha256)
    }

    fn register_verified_manifest_inner(
        &mut self,
        resolved: &ResolvedPointManifest,
        manifest_sha256: Option<String>,
    ) -> Result<(), StationManifestSetError> {
        if self.deployment_identity.is_some() {
            return Err(StationManifestSetError::AlreadySealed);
        }
        let identity = resolved
            .identity
            .as_ref()
            .ok_or(StationManifestSetError::MissingVerifiedIdentity)?;
        self.validate_identity(identity, resolved.artifact_generation)?;

        if !valid_id(&identity.driver_instance_id)
            || !valid_id(&identity.artifact_id)
            || !valid_id(&resolved.source_id)
            || resolved.point_ids.is_empty()
            || resolved.point_ids.len() > 4_096
        {
            return Err(StationManifestSetError::InvalidManifest);
        }
        if self.manifests.contains_key(&identity.driver_instance_id) {
            return Err(StationManifestSetError::DuplicateDriverInstance);
        }
        if self.manifests.len() >= MAX_STATION_WORKER_MANIFESTS {
            return Err(StationManifestSetError::StationWorkerLimitExceeded);
        }
        if self.points.len().saturating_add(resolved.point_ids.len()) > MAX_STATION_POINT_BINDINGS {
            return Err(StationManifestSetError::StationPointLimitExceeded);
        }
        if self
            .manifests
            .values()
            .any(|record| record.manifest_id == identity.artifact_id)
        {
            return Err(StationManifestSetError::DuplicateManifest);
        }

        let mut pending = BTreeMap::new();
        for point_id in &resolved.point_ids {
            if !valid_id(point_id)
                || pending.contains_key(point_id)
                || self.points.contains_key(point_id)
            {
                return Err(StationManifestSetError::DuplicatePoint(point_id.clone()));
            }
            pending.insert(
                point_id.clone(),
                StationPointSource {
                    point_id: point_id.clone(),
                    driver_instance_id: identity.driver_instance_id.clone(),
                    manifest_id: identity.artifact_id.clone(),
                    source_id: resolved.source_id.clone(),
                },
            );
        }

        let record = StationManifestRecord {
            driver_instance_id: identity.driver_instance_id.clone(),
            manifest_id: identity.artifact_id.clone(),
            source_id: resolved.source_id.clone(),
            point_ids: resolved.point_ids.clone(),
            manifest_sha256,
            protocol: resolved.protocol.clone(),
            bacnet_port_dispatches: resolved.bacnet_port_dispatches.clone(),
            bacnet_point_ports: resolved.bacnet_point_ports.clone(),
        };
        self.manifests
            .insert(identity.driver_instance_id.clone(), record);
        self.points.extend(pending);
        Ok(())
    }

    fn validate_identity(
        &self,
        identity: &VerifiedStationArtifactIdentity,
        resolved_generation: u64,
    ) -> Result<(), StationManifestSetError> {
        if identity.installation_id != self.scope.installation_id
            || identity.project_id != self.scope.project_id
            || identity.station_id != self.scope.station_id
        {
            return Err(StationManifestSetError::IdentityMismatch);
        }
        if resolved_generation != self.scope.artifact_generation
            || identity.generation != self.scope.artifact_generation
        {
            return Err(StationManifestSetError::GenerationMismatch);
        }
        Ok(())
    }

    /// Freeze the exact Station deployment membership. Every manifest must
    /// carry the digest already verified by TrustedManifestResolver.
    pub fn seal_deployment_identity(
        &mut self,
    ) -> Result<&StationDeploymentIdentity, StationManifestSetError> {
        if self.deployment_identity.is_none() {
            if self.manifests.is_empty() {
                return Err(StationManifestSetError::ManifestDigestMissing);
            }
            if self
                .manifests
                .values()
                .any(|record| record.manifest_sha256.is_none())
            {
                return Err(StationManifestSetError::ManifestDigestMissing);
            }
            let identity = StationDeploymentIdentity::from_verified_manifest_set(
                &self.scope.installation_id,
                &self.scope.project_id,
                &self.scope.station_id,
                self.scope.artifact_generation,
                self.manifests.values().map(|record| {
                    (
                        record.driver_instance_id.as_str(),
                        record.manifest_id.as_str(),
                        record.manifest_sha256.as_deref().expect("checked above"),
                        record.source_id.as_str(),
                        record.point_ids.as_slice(),
                    )
                }),
                self.manifests.len(),
                self.points.len(),
            );
            self.deployment_identity = Some(identity);
        }
        Ok(self
            .deployment_identity
            .as_ref()
            .expect("identity was initialized above"))
    }

    /// Seal the Runtime identity to the exact Station Artifact from a signed
    /// deployment envelope. Signature verification and Worker-manifest-set
    /// fingerprint matching happen before the Artifact ID enters Runtime state.
    pub fn seal_deployment_identity_for_signed_envelope(
        &mut self,
        signed: &SignedStationDeploymentEnvelope,
        trusted_deployment_keys: &BTreeMap<String, VerifyingKey>,
    ) -> Result<&StationDeploymentIdentity, StationManifestSetError> {
        signed
            .verify(trusted_deployment_keys)
            .map_err(|_| StationManifestSetError::DeploymentSignatureInvalid)?;

        let worker_identity = self.seal_deployment_identity()?.clone();
        let payload = &signed.envelope.payload;
        if payload.installation_id != self.scope.installation_id
            || payload.project_id != self.scope.project_id
            || payload.station_id != self.scope.station_id
            || payload.generation != self.scope.artifact_generation
            || payload.worker_manifest_set_sha256
                != hex_lower(worker_identity.manifest_set_sha256())
            || payload.worker_manifest_count != worker_identity.manifest_count()
            || payload.worker_point_count != worker_identity.point_count()
            || payload.artifact_id != payload.station_artifact.artifact_id
            || payload.artifact_payload_sha256 != payload.station_artifact.payload_sha256
            || payload.station_artifact.payload.deployment_generation
                != self.scope.artifact_generation
            || payload.station_artifact.payload.project_id != self.scope.project_id
            || payload.station_artifact.payload.station_id != self.scope.station_id
        {
            return Err(StationManifestSetError::DeploymentEnvelopeMismatch);
        }

        let bound = worker_identity
            .with_verified_station_artifact_id(&payload.artifact_id)
            .ok_or(StationManifestSetError::StationArtifactIdInvalid)?;
        self.deployment_identity = Some(bound);
        Ok(self
            .deployment_identity
            .as_ref()
            .expect("identity was bound above"))
    }

    pub fn deployment_identity(&self) -> Option<&StationDeploymentIdentity> {
        self.deployment_identity.as_ref()
    }

    pub fn scope(&self) -> &StationDeploymentScope {
        &self.scope
    }

    /// Deterministic read-only manifest records, including signed BACnet link and Point provenance.
    pub fn manifest_records(&self) -> impl Iterator<Item = &StationManifestRecord> {
        self.manifests.values()
    }

    pub fn manifest_count(&self) -> usize {
        self.manifests.len()
    }

    pub fn point_count(&self) -> usize {
        self.points.len()
    }

    /// Deterministic, read-only catalog. No live values or credentials.
    pub fn point_sources(&self) -> impl Iterator<Item = &StationPointSource> {
        self.points.values()
    }

    pub fn point_source(&self, point_id: &str) -> Option<&StationPointSource> {
        self.points.get(point_id)
    }

    /// Read a bounded selection through the sole Station Runtime owner.
    /// Selection is constrained to this verified manifest catalog; every
    /// returned value is checked against the catalog's source and generation.
    /// This is a read-only engineering/AI context path, never a command path.
    pub fn read_point_context(
        &self,
        client: &StationRuntimeControlClient,
        point_ids: &[String],
        timeout: Duration,
    ) -> Result<StationPointContextSnapshot, StationPointContextError> {
        if self.deployment_identity.is_none() {
            return Err(StationPointContextError::NotSealed);
        }
        if point_ids.is_empty() || point_ids.len() > MAX_POINT_SNAPSHOT_PAGE || timeout.is_zero() {
            return Err(StationPointContextError::InvalidSelection);
        }
        let mut selected = BTreeMap::new();
        for point_id in point_ids {
            let source = self
                .point_source(point_id)
                .ok_or_else(|| StationPointContextError::UnknownPoint(point_id.clone()))?;
            if selected.insert(point_id.as_str(), source).is_some() {
                return Err(StationPointContextError::InvalidSelection);
            }
        }
        let snapshot = client
            .point_snapshot_page(point_ids.to_vec(), timeout)
            .map_err(StationPointContextError::DataPlane)?;
        self.validate_point_context(point_ids, snapshot)
    }

    fn validate_point_context(
        &self,
        point_ids: &[String],
        snapshot: StationPointSnapshotBatch,
    ) -> Result<StationPointContextSnapshot, StationPointContextError> {
        if snapshot.station_id != self.scope.station_id
            || snapshot.generation != self.scope.artifact_generation
            || snapshot.deployment_identity.as_ref() != self.deployment_identity.as_ref()
        {
            return Err(StationPointContextError::SnapshotIdentityMismatch);
        }
        if snapshot.points.len() != point_ids.len() {
            return Err(StationPointContextError::SnapshotPointMismatch);
        }

        let mut entries = Vec::with_capacity(snapshot.points.len());
        for (expected_id, point) in point_ids.iter().zip(snapshot.points) {
            if point.point_id != *expected_id {
                return Err(StationPointContextError::SnapshotPointMismatch);
            }
            let source = self
                .point_source(expected_id)
                .ok_or_else(|| StationPointContextError::UnknownPoint(expected_id.clone()))?;
            if let Some(value) = point.value.as_ref() {
                if value.source_id != source.source_id {
                    return Err(StationPointContextError::PointSourceMismatch(
                        expected_id.clone(),
                    ));
                }
                if value.generation != self.scope.artifact_generation {
                    return Err(StationPointContextError::PointGenerationMismatch(
                        expected_id.clone(),
                    ));
                }
            }
            entries.push(StationPointContextEntry {
                point_id: expected_id.clone(),
                driver_instance_id: source.driver_instance_id.clone(),
                manifest_id: source.manifest_id.clone(),
                source_id: source.source_id.clone(),
                value: point.value,
            });
        }

        Ok(StationPointContextSnapshot {
            station_id: snapshot.station_id,
            generation: snapshot.generation,
            runtime_state: snapshot.runtime_state,
            deployment_identity: snapshot
                .deployment_identity
                .expect("identity equality checked above"),
            points: entries,
        })
    }

    pub fn manifests(&self) -> impl Iterator<Item = &StationManifestRecord> {
        self.manifests.values()
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_admission::DriverProtocol;
    use crate::host_control::FbdInputBinding;
    use serde_json::Value;

    fn scope() -> StationDeploymentScope {
        StationDeploymentScope {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            artifact_generation: 7,
        }
    }

    fn manifest(driver: &str, id: &str, points: &[&str]) -> ResolvedPointManifest {
        ResolvedPointManifest {
            identity: Some(VerifiedStationArtifactIdentity {
                installation_id: "install-a".into(),
                project_id: "project-a".into(),
                station_id: "station-a".into(),
                driver_instance_id: driver.into(),
                artifact_id: id.into(),
                generation: 7,
            }),
            verified_manifest_sha256: Some("a".repeat(64)),
            artifact_generation: 7,
            protocol: DriverProtocol::BacnetIp,
            source_id: format!("worker:{driver}"),
            point_ids: points.iter().map(|point| (*point).to_owned()).collect(),
            point_bindings: Value::Null,
            fbd_input_bindings: Vec::<FbdInputBinding>::new(),
            bacnet_port_dispatches: Vec::new(),
            bacnet_point_ports: Vec::new(),
            serial_config: None,
        }
    }

    #[test]
    fn aggregates_multiple_workers_into_one_station_catalog() {
        let mut set = VerifiedStationManifestSet::new(scope()).unwrap();
        set.register_verified_manifest(&manifest(
            "bacnet-1",
            "manifest-a",
            &["ahu.sat", "ahu.rat"],
        ))
        .unwrap();
        set.register_verified_manifest(&manifest("modbus-1", "manifest-b", &["pump.speed"]))
            .unwrap();

        assert_eq!(set.manifest_count(), 2);
        assert_eq!(set.point_count(), 3);
        assert_eq!(
            set.point_source("pump.speed").unwrap().driver_instance_id,
            "modbus-1"
        );
        assert_eq!(
            set.point_sources()
                .map(|point| point.point_id.as_str())
                .collect::<Vec<_>>(),
            vec!["ahu.rat", "ahu.sat", "pump.speed"]
        );
    }

    #[test]
    fn rejects_unverified_or_cross_station_manifest_without_mutation() {
        let mut set = VerifiedStationManifestSet::new(scope()).unwrap();
        let mut unverified = manifest("bacnet-1", "manifest-a", &["ahu.sat"]);
        unverified.identity = None;
        assert_eq!(
            set.register_verified_manifest(&unverified),
            Err(StationManifestSetError::MissingVerifiedIdentity)
        );

        let mut wrong_station = manifest("bacnet-1", "manifest-a", &["ahu.sat"]);
        wrong_station.identity.as_mut().unwrap().station_id = "other-station".into();
        assert_eq!(
            set.register_verified_manifest(&wrong_station),
            Err(StationManifestSetError::IdentityMismatch)
        );
        assert_eq!(set.manifest_count(), 0);
        assert_eq!(set.point_count(), 0);
    }

    #[test]
    fn station_manifest_set_enforces_worker_capacity() {
        let mut set = VerifiedStationManifestSet::new(scope()).unwrap();
        for index in 0..MAX_STATION_WORKER_MANIFESTS {
            let driver = format!("worker-{index}");
            let manifest_id = format!("manifest-{index}");
            let point_id = format!("point-{index}");
            let resolved = manifest(&driver, &manifest_id, &[point_id.as_str()]);
            set.register_verified_manifest(&resolved).unwrap();
        }
        let overflow = manifest("worker-overflow", "manifest-overflow", &["point-overflow"]);
        assert_eq!(
            set.register_verified_manifest(&overflow),
            Err(StationManifestSetError::StationWorkerLimitExceeded)
        );
        assert_eq!(set.manifest_count(), MAX_STATION_WORKER_MANIFESTS);
        assert_eq!(set.point_count(), MAX_STATION_WORKER_MANIFESTS);
    }

    #[test]
    fn sealing_requires_verified_digest_and_freezes_membership() {
        let mut missing_digest = VerifiedStationManifestSet::new(scope()).unwrap();
        let mut unresolved = manifest("bacnet-1", "manifest-a", &["ahu.sat"]);
        unresolved.verified_manifest_sha256 = None;
        missing_digest
            .register_verified_manifest(&unresolved)
            .unwrap();
        assert_eq!(
            missing_digest.seal_deployment_identity(),
            Err(StationManifestSetError::ManifestDigestMissing)
        );

        let mut sealed = VerifiedStationManifestSet::new(scope()).unwrap();
        sealed
            .register_verified_manifest(&manifest("bacnet-1", "manifest-a", &["ahu.sat"]))
            .unwrap();
        let identity = sealed.seal_deployment_identity().unwrap().clone();
        assert_eq!(identity.manifest_count(), 1);
        assert_eq!(identity.point_count(), 1);
        assert_eq!(
            sealed.register_verified_manifest(&manifest("modbus-1", "manifest-b", &["pump.speed"])),
            Err(StationManifestSetError::AlreadySealed)
        );
        assert_eq!(sealed.deployment_identity(), Some(&identity));
        assert_eq!(sealed.point_count(), 1);
    }

    #[test]
    fn rejects_generation_and_duplicate_ownership_conflicts() {
        let mut set = VerifiedStationManifestSet::new(scope()).unwrap();
        let mut stale = manifest("bacnet-1", "manifest-a", &["ahu.sat"]);
        stale.artifact_generation = 6;
        stale.identity.as_mut().unwrap().generation = 6;
        assert_eq!(
            set.register_verified_manifest(&stale),
            Err(StationManifestSetError::GenerationMismatch)
        );

        set.register_verified_manifest(&manifest("bacnet-1", "manifest-a", &["ahu.sat"]))
            .unwrap();
        assert_eq!(
            set.register_verified_manifest(&manifest("bacnet-1", "manifest-b", &["ahu.rat"])),
            Err(StationManifestSetError::DuplicateDriverInstance)
        );
        assert_eq!(
            set.register_verified_manifest(&manifest("modbus-1", "manifest-b", &["ahu.sat"])),
            Err(StationManifestSetError::DuplicatePoint("ahu.sat".into()))
        );
        assert_eq!(set.manifest_count(), 1);
        assert_eq!(set.point_count(), 1);
    }

    fn point_value(source_id: &str, generation: u64) -> PointValue {
        PointValue {
            value: serde_json::json!(21.5),
            quality: crate::station_runtime::PointQuality::Uncertain,
            source_timestamp_ns: None,
            receive_timestamp_ns: 10,
            server_timestamp_ns: 11,
            source_id: source_id.into(),
            generation,
            sequence: 4,
            status_flags: 0,
            schema_version: 1,
        }
    }

    fn snapshot(
        point_id: &str,
        value: Option<PointValue>,
        deployment_identity: Option<StationDeploymentIdentity>,
    ) -> StationPointSnapshotBatch {
        StationPointSnapshotBatch {
            station_id: "station-a".into(),
            generation: 7,
            runtime_state: StationRuntimeState::Running,
            deployment_identity,
            points: vec![crate::station_control_service::PointSnapshotEntry {
                point_id: point_id.into(),
                value,
                last_write_value: None,
            }],
        }
    }

    #[test]
    fn point_context_reads_through_runtime_owner_with_exact_deployment_identity() {
        let mut set = VerifiedStationManifestSet::new(scope()).unwrap();
        set.register_verified_manifest(&manifest("bacnet-1", "manifest-a", &["ahu.sat"]))
            .unwrap();
        let identity = set.seal_deployment_identity().unwrap().clone();
        let mut runtime =
            crate::station_runtime::StationRuntime::new_with_deployment_identity(identity).unwrap();
        runtime.start().unwrap();
        let service = crate::station_control_service::StationRuntimeControlService::start(
            runtime,
            crate::station_control_service::StationMonotonicClock::new(),
        )
        .unwrap();
        let client = service.client();
        let context = set
            .read_point_context(&client, &["ahu.sat".to_owned()], Duration::from_secs(2))
            .unwrap();
        assert_eq!(context.station_id, "station-a");
        assert_eq!(context.generation, 7);
        assert_eq!(context.deployment_identity.manifest_count(), 1);
        assert_eq!(context.points.len(), 1);
        assert!(context.points[0].value.is_none());
        service.shutdown().unwrap();
    }

    #[test]
    fn point_context_preserves_missing_and_uncertain_values() {
        let mut set = VerifiedStationManifestSet::new(scope()).unwrap();
        set.register_verified_manifest(&manifest("bacnet-1", "manifest-a", &["ahu.sat"]))
            .unwrap();
        let identity = set.seal_deployment_identity().unwrap().clone();

        let missing_snapshot = snapshot("ahu.sat", None, Some(identity.clone()));
        let missing = set
            .validate_point_context(&["ahu.sat".into()], missing_snapshot)
            .unwrap();
        assert!(missing.points[0].value.is_none());

        let present = set
            .validate_point_context(
                &["ahu.sat".into()],
                snapshot(
                    "ahu.sat",
                    Some(point_value("worker:bacnet-1", 7)),
                    Some(identity.clone()),
                ),
            )
            .unwrap();
        let value = present.points[0].value.as_ref().unwrap();
        assert_eq!(
            value.quality,
            crate::station_runtime::PointQuality::Uncertain
        );
        assert_eq!(value.sequence, 4);
        assert_eq!(value.source_timestamp_ns, None);
    }

    #[test]
    fn point_context_rejects_runtime_identity_source_and_generation_mismatch() {
        let mut set = VerifiedStationManifestSet::new(scope()).unwrap();
        set.register_verified_manifest(&manifest("bacnet-1", "manifest-a", &["ahu.sat"]))
            .unwrap();
        let identity = set.seal_deployment_identity().unwrap().clone();

        let mut wrong_station = snapshot("ahu.sat", None, Some(identity.clone()));
        wrong_station.station_id = "other-station".into();
        assert_eq!(
            set.validate_point_context(&["ahu.sat".into()], wrong_station),
            Err(StationPointContextError::SnapshotIdentityMismatch)
        );
        assert_eq!(
            set.validate_point_context(
                &["ahu.sat".into()],
                snapshot(
                    "ahu.sat",
                    Some(point_value("worker:other", 7)),
                    Some(identity.clone())
                ),
            ),
            Err(StationPointContextError::PointSourceMismatch(
                "ahu.sat".into()
            ))
        );
        let points = vec!["ahu.sat".to_owned()];
        let changed_digest = "b".repeat(64);
        let changed_deployment = StationDeploymentIdentity::from_verified_manifest_set(
            "install-a",
            "project-a",
            "station-a",
            7,
            [(
                "bacnet-1",
                "manifest-a",
                changed_digest.as_str(),
                "worker:bacnet-1",
                points.as_slice(),
            )],
            1,
            1,
        );
        assert_eq!(
            set.validate_point_context(
                &["ahu.sat".into()],
                snapshot("ahu.sat", None, Some(changed_deployment)),
            ),
            Err(StationPointContextError::SnapshotIdentityMismatch)
        );
        assert_eq!(
            set.validate_point_context(
                &["ahu.sat".into()],
                snapshot(
                    "ahu.sat",
                    Some(point_value("worker:bacnet-1", 6)),
                    Some(identity)
                ),
            ),
            Err(StationPointContextError::PointGenerationMismatch(
                "ahu.sat".into()
            ))
        );
    }
}

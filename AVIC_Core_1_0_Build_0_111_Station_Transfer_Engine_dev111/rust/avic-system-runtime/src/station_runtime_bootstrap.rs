//! Verified Station Runtime bootstrap manifest catalog.
//!
//! The signed deployment envelope commits to the complete Worker-manifest set
//! by digest and counts. This bootstrap document supplies the lookup coordinates
//! needed to resolve those exact manifests; it is not itself an authority.
//! Every resolved manifest is signature-checked by TrustedManifestResolver,
//! then the complete set is sealed against the signed deployment envelope
//! before a StationDeploymentIdentity can be used to construct StationRuntime.

use crate::fbd_runtime::{FbdExecutionEngine, MAX_FBD_BLOCKS_PER_TICK};
use crate::host_control::TrustedManifestResolver;
use crate::ipc::WorkerScope;
use crate::station_deployment_envelope::SignedStationDeploymentEnvelope;
use crate::station_deployment_identity::StationDeploymentIdentity;
use crate::station_manifest_set::{
    StationDeploymentScope, StationManifestSetError, VerifiedStationManifestSet,
};
use crate::station_runtime::StationRuntime;
use avic_engineering_core::station_artifact_draft::StationArtifactDraft;
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::time::{Duration, Instant};
use zeroize::Zeroize;

pub const STATION_RUNTIME_BOOTSTRAP_SCHEMA_VERSION: u16 = 1;
const MAX_BOOTSTRAP_MANIFESTS: usize = 1024;
/// Bound the complete signed deployment + manifest lookup document before JSON decoding.
pub const MAX_STATION_RUNTIME_BOOTSTRAP_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationRuntimeManifestReference {
    pub worker_id: String,
    pub driver_instance_id: String,
    pub profile_id: String,
    pub manifest_id: String,
    pub manifest_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationRuntimeBootstrap {
    pub schema_version: u16,
    /// Exact manifest lookup coordinates. Trust comes only from the resolver
    /// and the signed envelope's manifest-set digest, never from this list.
    pub manifests: Vec<StationRuntimeManifestReference>,
}

/// Complete on-disk bootstrap document. The signature covers the deployment
/// envelope; the manifest lookup list is subsequently checked against its
/// signed manifest-set digest and count. Unknown fields are rejected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationRuntimeBootstrapBundle {
    pub signed_deployment: SignedStationDeploymentEnvelope,
    pub runtime: StationRuntimeBootstrap,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationRuntimeBootstrapError {
    UnsupportedSchema,
    BootstrapDocumentTooLarge,
    BootstrapDocumentInvalid,
    BootstrapDocumentReadFailed,
    EmptyManifestSet,
    ManifestLimitExceeded,
    ManifestCountMismatch,
    InvalidWorkerScope,
    InvalidProfileId,
    InvalidManifestId,
    InvalidManifestDigest,
    DuplicateWorker,
    DuplicateDriverInstance,
    DuplicateManifest,
    ArtifactBindingBlockUnresolved(String),
    ArtifactInputPointBindingUnresolved(String),
    DeploymentIdentityMissing,
    ArtifactDigestInvalid,
    ArtifactSchemaUnsupported,
    ArtifactIdentityMismatch,
    FbdRegistryUnavailable,
    FbdEngineRejected,
    RuntimeConstructionRejected,
    FbdInstallRejected,
    FbdBindingRejected,
    FbdScheduleRejected,
    StationModelRejected,
    DeploymentSignatureInvalid,
    ManifestResolveFailed(&'static str),
    ManifestSet(StationManifestSetError),
}

/// A deployment payload that crossed the Station trust boundary.
///
/// The identity is sealed against the signed Worker-manifest set and exact
/// Station Artifact. Keeping the Artifact beside that identity prevents a
/// runtime constructor from accidentally pairing a trusted identity with an
/// unrelated or merely caller-supplied FBD graph.
#[derive(Clone, Debug)]
pub struct VerifiedStationRuntimeDeployment {
    identity: StationDeploymentIdentity,
    station_artifact: StationArtifactDraft,
}

impl VerifiedStationRuntimeDeployment {
    pub fn identity(&self) -> &StationDeploymentIdentity {
        &self.identity
    }

    pub fn station_artifact(&self) -> &StationArtifactDraft {
        &self.station_artifact
    }

    pub fn into_parts(self) -> (StationDeploymentIdentity, StationArtifactDraft) {
        (self.identity, self.station_artifact)
    }

    /// Build the real Station Runtime from this verified deployment.
    ///
    /// The FBD IR is recompiled by the Runtime engine, all point bindings are
    /// installed before start, and the scan schedule is mandatory. The caller
    /// supplies the site-approved scan period and monotonic first deadline;
    /// there is deliberately no silent default period in the signed artifact.
    pub fn build_station_runtime(
        self,
        scan_period: Duration,
        first_deadline: Instant,
        execution_budget: Duration,
    ) -> Result<StationRuntime, StationRuntimeBootstrapError> {
        if !self
            .station_artifact
            .verify_digest()
            .map_err(|_| StationRuntimeBootstrapError::ArtifactDigestInvalid)?
        {
            return Err(StationRuntimeBootstrapError::ArtifactDigestInvalid);
        }

        let payload = &self.station_artifact.payload;
        if payload.schema_version
            != avic_engineering_core::station_artifact_draft::STATION_ARTIFACT_DRAFT_SCHEMA_VERSION
        {
            return Err(StationRuntimeBootstrapError::ArtifactSchemaUnsupported);
        }
        if self.identity.station_artifact_id() != Some(self.station_artifact.artifact_id.as_str())
            || self.identity.project_id() != payload.project_id.as_str()
            || self.identity.station_id() != payload.station_id.as_str()
            || self.identity.generation() != payload.deployment_generation
            || payload.station.id != payload.station_id
            || payload.station.revision != payload.station_revision
            || payload.station.revision == 0
        {
            return Err(StationRuntimeBootstrapError::ArtifactIdentityMismatch);
        }

        let registry = avic_engineering_core::standard_logic_block_registry()
            .map_err(|_| StationRuntimeBootstrapError::FbdRegistryUnavailable)?;
        let block_limit = payload
            .fbd_ir
            .blocks
            .len()
            .clamp(1, MAX_FBD_BLOCKS_PER_TICK);
        let engine = FbdExecutionEngine::new(
            &registry,
            payload.fbd_ir.clone(),
            self.identity.generation(),
            self.station_artifact.artifact_id.clone(),
            block_limit,
            execution_budget,
        )
        .map_err(|_| StationRuntimeBootstrapError::FbdEngineRejected)?;

        let mut runtime = StationRuntime::new_with_deployment_identity(self.identity)
            .map_err(|_| StationRuntimeBootstrapError::RuntimeConstructionRejected)?;
        runtime
            .install_station_model(payload.station.clone(), payload.driver_catalog.clone())
            .map_err(|_| StationRuntimeBootstrapError::StationModelRejected)?;
        runtime
            .install_fbd_engine(engine)
            .map_err(|_| StationRuntimeBootstrapError::FbdInstallRejected)?;

        for binding in &payload.bindings {
            // Input bindings target the OUT port of a typed external-input
            // block. Other bindings must resolve to a real compiled output port.
            // A failed input bind has no side effect, so it is safe to try the
            // output mapping next.
            let bound = (binding.port_id == "OUT"
                && runtime
                    .bind_fbd_input(&binding.point_id, &binding.block_id)
                    .is_ok())
                || runtime
                    .bind_fbd_output(&binding.point_id, &binding.block_id, &binding.port_id)
                    .is_ok();
            if !bound {
                return Err(StationRuntimeBootstrapError::FbdBindingRejected);
            }
        }

        runtime
            .configure_fbd_schedule(scan_period, first_deadline)
            .map_err(|_| StationRuntimeBootstrapError::FbdScheduleRejected)?;
        Ok(runtime)
    }
}

impl StationRuntimeBootstrapBundle {
    /// Verify the signed deployment and all Worker manifests, then return the
    /// exact signed FBD Artifact together with the identity sealed to it.
    /// This is the only supported input pair for the production Runtime
    /// assembly step; callers must not rebuild either half independently.
    pub fn resolve_verified_deployment(
        &self,
        deployment_keys: &BTreeMap<String, VerifyingKey>,
        resolver: &dyn TrustedManifestResolver,
    ) -> Result<VerifiedStationRuntimeDeployment, StationRuntimeBootstrapError> {
        let manifests = self.resolve_and_seal(deployment_keys, resolver)?;
        let identity = manifests
            .deployment_identity()
            .cloned()
            .ok_or(StationRuntimeBootstrapError::DeploymentIdentityMissing)?;
        Ok(VerifiedStationRuntimeDeployment {
            identity,
            station_artifact: self
                .signed_deployment
                .envelope
                .payload
                .station_artifact
                .clone(),
        })
    }

    /// Read one bounded bootstrap document. The caller must open the file from
    /// a service-owned, non-symlink configuration directory; this function
    /// enforces the byte limit before parsing and never accepts trailing data.
    pub fn read_from<R: Read>(reader: R) -> Result<Self, StationRuntimeBootstrapError> {
        let mut bytes = Vec::new();
        reader
            .take((MAX_STATION_RUNTIME_BOOTSTRAP_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| StationRuntimeBootstrapError::BootstrapDocumentReadFailed)?;
        if bytes.is_empty() || bytes.len() > MAX_STATION_RUNTIME_BOOTSTRAP_BYTES {
            bytes.zeroize();
            return Err(StationRuntimeBootstrapError::BootstrapDocumentTooLarge);
        }
        let decoded = serde_json::from_slice::<Self>(&bytes)
            .map_err(|_| StationRuntimeBootstrapError::BootstrapDocumentInvalid);
        bytes.zeroize();
        decoded
    }

    /// Verify the deployment signature, resolve every trusted Worker manifest,
    /// and seal the exact deployment identity before returning it to a runtime
    /// constructor. This method does not create an unverified StationRuntime.
    pub fn resolve_and_seal(
        &self,
        deployment_keys: &BTreeMap<String, VerifyingKey>,
        resolver: &dyn TrustedManifestResolver,
    ) -> Result<VerifiedStationManifestSet, StationRuntimeBootstrapError> {
        self.runtime
            .resolve_and_seal(&self.signed_deployment, deployment_keys, resolver)
    }
}

impl StationRuntimeBootstrap {
    /// Resolve every listed manifest from the trusted artifact store and seal
    /// the resulting catalog against the deployment authority's signed digest.
    /// No identity is returned if any entry is missing, untrusted, duplicated,
    /// out of scope, from another generation, or absent from the signed set.
    pub fn resolve_and_seal(
        &self,
        signed: &SignedStationDeploymentEnvelope,
        deployment_keys: &BTreeMap<String, VerifyingKey>,
        resolver: &dyn TrustedManifestResolver,
    ) -> Result<VerifiedStationManifestSet, StationRuntimeBootstrapError> {
        signed
            .verify(deployment_keys)
            .map_err(|_| StationRuntimeBootstrapError::DeploymentSignatureInvalid)?;
        self.validate_references(signed)?;

        let payload = &signed.envelope.payload;
        let scope = StationDeploymentScope {
            installation_id: payload.installation_id.clone(),
            project_id: payload.project_id.clone(),
            station_id: payload.station_id.clone(),
            artifact_generation: payload.generation,
        };
        let mut manifests = VerifiedStationManifestSet::new(scope)
            .map_err(StationRuntimeBootstrapError::ManifestSet)?;

        for reference in &self.manifests {
            let worker_scope = WorkerScope {
                installation_id: payload.installation_id.clone(),
                project_id: payload.project_id.clone(),
                station_id: payload.station_id.clone(),
                driver_instance_id: reference.driver_instance_id.clone(),
                worker_id: reference.worker_id.clone(),
            };
            let resolved = resolver
                .resolve(
                    &worker_scope,
                    &reference.profile_id,
                    &reference.manifest_id,
                    &reference.manifest_sha256,
                )
                .map_err(StationRuntimeBootstrapError::ManifestResolveFailed)?;
            manifests
                .register_verified_manifest(&resolved)
                .map_err(StationRuntimeBootstrapError::ManifestSet)?;
        }

        // Re-check FBD bindings at the receiving Station. Only bindings
        // attached to external Worker-input blocks must resolve in the signed
        // Worker manifest set. FBD-produced Station points are local outputs
        // and must not be incorrectly required to exist in a Worker manifest.
        let fbd_blocks = payload
            .station_artifact
            .payload
            .fbd_ir
            .blocks
            .iter()
            .map(|block| (block.id.as_str(), block.type_id.as_str()))
            .collect::<BTreeMap<_, _>>();
        for binding in &payload.station_artifact.payload.bindings {
            let block_type = fbd_blocks
                .get(binding.block_id.as_str())
                .copied()
                .ok_or_else(|| {
                    StationRuntimeBootstrapError::ArtifactBindingBlockUnresolved(
                        binding.block_id.clone(),
                    )
                })?;
            let is_worker_input =
                matches!(block_type, "avic.io.bool_input" | "avic.io.float64_input");
            if is_worker_input
                && (binding.port_id != "OUT" || manifests.point_source(&binding.point_id).is_none())
            {
                return Err(
                    StationRuntimeBootstrapError::ArtifactInputPointBindingUnresolved(
                        binding.point_id.clone(),
                    ),
                );
            }
        }

        manifests
            .seal_deployment_identity_for_signed_envelope(signed, deployment_keys)
            .map_err(StationRuntimeBootstrapError::ManifestSet)?;
        Ok(manifests)
    }

    fn validate_references(
        &self,
        signed: &SignedStationDeploymentEnvelope,
    ) -> Result<(), StationRuntimeBootstrapError> {
        let payload = &signed.envelope.payload;
        self.validate_reference_catalog(
            payload.worker_manifest_count,
            &payload.installation_id,
            &payload.project_id,
            &payload.station_id,
        )
    }

    fn validate_reference_catalog(
        &self,
        expected_manifest_count: usize,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> Result<(), StationRuntimeBootstrapError> {
        if self.schema_version != STATION_RUNTIME_BOOTSTRAP_SCHEMA_VERSION {
            return Err(StationRuntimeBootstrapError::UnsupportedSchema);
        }
        if self.manifests.is_empty() {
            return Err(StationRuntimeBootstrapError::EmptyManifestSet);
        }
        if self.manifests.len() > MAX_BOOTSTRAP_MANIFESTS {
            return Err(StationRuntimeBootstrapError::ManifestLimitExceeded);
        }
        if self.manifests.len() != expected_manifest_count {
            return Err(StationRuntimeBootstrapError::ManifestCountMismatch);
        }

        let mut workers = BTreeSet::new();
        let mut drivers = BTreeSet::new();
        let mut manifest_ids = BTreeSet::new();
        for reference in &self.manifests {
            let scope = WorkerScope {
                installation_id: installation_id.to_owned(),
                project_id: project_id.to_owned(),
                station_id: station_id.to_owned(),
                driver_instance_id: reference.driver_instance_id.clone(),
                worker_id: reference.worker_id.clone(),
            };
            scope
                .validate()
                .map_err(|_| StationRuntimeBootstrapError::InvalidWorkerScope)?;
            crate::station_artifact_resolver::validate_artifact_identifier(
                &reference.profile_id,
                "invalid_profile_id",
            )
            .map_err(|_| StationRuntimeBootstrapError::InvalidProfileId)?;
            crate::station_artifact_resolver::validate_artifact_identifier(
                &reference.manifest_id,
                "invalid_manifest_id",
            )
            .map_err(|_| StationRuntimeBootstrapError::InvalidManifestId)?;
            if reference.manifest_sha256.len() != 64
                || !reference
                    .manifest_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return Err(StationRuntimeBootstrapError::InvalidManifestDigest);
            }
            if !workers.insert(reference.worker_id.as_str()) {
                return Err(StationRuntimeBootstrapError::DuplicateWorker);
            }
            if !drivers.insert(reference.driver_instance_id.as_str()) {
                return Err(StationRuntimeBootstrapError::DuplicateDriverInstance);
            }
            if !manifest_ids.insert(reference.manifest_id.as_str()) {
                return Err(StationRuntimeBootstrapError::DuplicateManifest);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference() -> StationRuntimeManifestReference {
        StationRuntimeManifestReference {
            worker_id: "00000000-0000-4000-8000-000000000001".into(),
            driver_instance_id: "driver-a".into(),
            profile_id: "bacnet-ip".into(),
            manifest_id: "manifest-a".into(),
            manifest_sha256: "a".repeat(64),
        }
    }

    fn bootstrap(reference: StationRuntimeManifestReference) -> StationRuntimeBootstrap {
        StationRuntimeBootstrap {
            schema_version: STATION_RUNTIME_BOOTSTRAP_SCHEMA_VERSION,
            manifests: vec![reference],
        }
    }

    #[test]
    fn bootstrap_bundle_rejects_unknown_fields_and_malformed_json() {
        let unknown = br#"{"signed_deployment":{},"runtime":{},"extra":true}"#;
        assert_eq!(
            StationRuntimeBootstrapBundle::read_from(&unknown[..]).unwrap_err(),
            StationRuntimeBootstrapError::BootstrapDocumentInvalid
        );
        assert_eq!(
            StationRuntimeBootstrapBundle::read_from(&b"{"[..]).unwrap_err(),
            StationRuntimeBootstrapError::BootstrapDocumentInvalid
        );
    }

    #[test]
    fn bootstrap_bundle_enforces_document_size_before_decode() {
        let oversized = vec![b' '; MAX_STATION_RUNTIME_BOOTSTRAP_BYTES + 1];
        assert_eq!(
            StationRuntimeBootstrapBundle::read_from(&oversized[..]).unwrap_err(),
            StationRuntimeBootstrapError::BootstrapDocumentTooLarge
        );
    }

    #[test]
    fn rejects_empty_or_count_mismatched_catalog() {
        let empty = StationRuntimeBootstrap {
            schema_version: STATION_RUNTIME_BOOTSTRAP_SCHEMA_VERSION,
            manifests: Vec::new(),
        };
        assert_eq!(
            empty.validate_reference_catalog(0, "install", "project", "station"),
            Err(StationRuntimeBootstrapError::EmptyManifestSet)
        );
        assert_eq!(
            bootstrap(reference()).validate_reference_catalog(2, "install", "project", "station"),
            Err(StationRuntimeBootstrapError::ManifestCountMismatch)
        );
    }

    #[test]
    fn rejects_uppercase_or_malformed_manifest_digest() {
        let mut entry = reference();
        entry.manifest_sha256 = "A".repeat(64);
        assert_eq!(
            bootstrap(entry).validate_reference_catalog(1, "install", "project", "station"),
            Err(StationRuntimeBootstrapError::InvalidManifestDigest)
        );
    }

    #[test]
    fn rejects_duplicate_worker_and_driver_bindings() {
        let mut entry = reference();
        entry.worker_id = "00000000-0000-4000-8000-000000000002".into();
        let mut duplicate_driver = bootstrap(reference());
        duplicate_driver.manifests.push(entry.clone());
        assert_eq!(
            duplicate_driver.validate_reference_catalog(2, "install", "project", "station"),
            Err(StationRuntimeBootstrapError::DuplicateDriverInstance)
        );

        let mut second = reference();
        second.driver_instance_id = "driver-b".into();
        let mut duplicate_worker = bootstrap(reference());
        duplicate_worker.manifests.push(second);
        assert_eq!(
            duplicate_worker.validate_reference_catalog(2, "install", "project", "station"),
            Err(StationRuntimeBootstrapError::DuplicateWorker)
        );
    }
}

#[cfg(test)]
mod runtime_build_tests {
    use super::*;
    use avic_engineering_core::{
        compile_graph, standard_logic_block_registry,
        transactional_engineering_store::CompiledStationApplication, FbdGraph,
    };

    fn verified_deployment() -> VerifiedStationRuntimeDeployment {
        let registry = standard_logic_block_registry().unwrap();
        let ir = compile_graph(&registry, &FbdGraph::default()).unwrap();
        let compiled = CompiledStationApplication {
            snapshot_generation: "snapshot-1".into(),
            project_id: "project-a".into(),
            project_revision: 1,
            application_id: "application-a".into(),
            application_revision: 1,
            station_id: "station-a".into(),
            station_revision: 1,
            station_document_revision: 1,
            binding_document_revision: 1,
            station: avic_engineering_core::station_model::Station {
                id: "station-a".into(),
                name: "Station A".into(),
                revision: 1,
                networks: vec![],
                points: vec![],
                bacnet_schedules: vec![],
                bacnet_calendars: vec![],
                bacnet_notification_classes: vec![],
                bacnet_event_enrollments: vec![],
                bacnet_trend_logs: vec![],
                interlocks: vec![],
            },
            driver_catalog: vec![],
            bindings: Vec::new(),
            ir,
        };
        let artifact = StationArtifactDraft::from_compiled_station(&compiled, 7).unwrap();
        let points: Vec<String> = Vec::new();
        let manifest_hash = "a".repeat(64);
        let identity = StationDeploymentIdentity::from_verified_manifest_set(
            "installation-a",
            "project-a",
            "station-a",
            7,
            [(
                "driver-a",
                "manifest-a",
                manifest_hash.as_str(),
                "worker:driver-a",
                points.as_slice(),
            )],
            1,
            0,
        )
        .with_verified_station_artifact_id(&artifact.artifact_id)
        .unwrap();
        VerifiedStationRuntimeDeployment {
            identity,
            station_artifact: artifact,
        }
    }

    #[test]
    fn verified_artifact_builds_prepared_station_runtime_with_fbd_schedule() {
        let deployment = verified_deployment();
        let runtime = deployment
            .build_station_runtime(
                Duration::from_millis(100),
                Instant::now() + Duration::from_millis(100),
                Duration::from_millis(10),
            )
            .unwrap();

        assert_eq!(
            runtime.deployment_identity().unwrap().station_id(),
            "station-a"
        );
        assert_eq!(runtime.deployment_identity().unwrap().generation(), 7);
        assert!(runtime.next_fbd_deadline().is_some());
    }

    #[test]
    fn runtime_builder_rejects_artifact_payload_changed_after_verification() {
        let mut deployment = verified_deployment();
        deployment.station_artifact.payload.station_revision += 1;

        assert!(matches!(
            deployment.build_station_runtime(
                Duration::from_millis(100),
                Instant::now() + Duration::from_millis(100),
                Duration::from_millis(10),
            ),
            Err(StationRuntimeBootstrapError::ArtifactDigestInvalid),
        ));
    }
}

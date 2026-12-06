//! Immutable Point Class registry resolved from a verified Station Manifest.
//!
//! The caller MUST verify the Manifest signature, digest, Artifact ID and
//! Generation before constructing this registry. This module validates the
//! Point Class catalog and bindings; it does not verify signatures or parse
//! deployment packages itself.

use crate::point_freshness::{PointClassDescriptor, PointClassValidationError};
use crate::point_value_v2::{WorkerSampleV2, WorkerSampleV2Error};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestPointClassBinding {
    pub point_id: String,
    pub source_id: String,
    pub class_id: String,
    pub class_version: String,
}

/// Untrusted Manifest-derived data. It must come from a signature-verified,
/// integrity-checked and Generation-fenced Station Artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationManifestPointClassCatalog {
    pub generation: u64,
    pub classes: Vec<PointClassDescriptor>,
    pub bindings: Vec<ManifestPointClassBinding>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointClassRegistryError {
    InvalidManifestGeneration,
    InvalidPointId,
    InvalidSourceId,
    InvalidClassDescriptor {
        class_id: String,
        class_version: String,
        reason: PointClassValidationError,
    },
    DuplicateClassDescriptor {
        class_id: String,
        class_version: String,
    },
    DuplicatePointBinding {
        point_id: String,
    },
    UnknownPoint {
        point_id: String,
    },
    UnknownPointClass {
        class_id: String,
        class_version: String,
    },
    SourceBindingMismatch {
        point_id: String,
    },
    GenerationMismatch {
        expected: u64,
        actual: u64,
    },
    InvalidWorkerSample(WorkerSampleV2Error),
}

#[derive(Clone, Debug)]
pub struct PointClassRegistry {
    generation: u64,
    classes: BTreeMap<(String, String), PointClassDescriptor>,
    bindings: BTreeMap<String, ManifestPointClassBinding>,
}

fn valid_identifier(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

impl PointClassRegistry {
    /// Build an immutable registry after the caller has verified the signed
    /// Station Manifest and fenced its Generation. No implicit/default class
    /// is ever selected.
    pub fn load_after_manifest_verification(
        catalog: StationManifestPointClassCatalog,
    ) -> Result<Self, PointClassRegistryError> {
        if catalog.generation == 0 {
            return Err(PointClassRegistryError::InvalidManifestGeneration);
        }

        let mut classes = BTreeMap::new();
        for descriptor in catalog.classes {
            descriptor.validate().map_err(|reason| {
                PointClassRegistryError::InvalidClassDescriptor {
                    class_id: descriptor.class_id.clone(),
                    class_version: descriptor.class_version.clone(),
                    reason,
                }
            })?;
            let key = (
                descriptor.class_id.clone(),
                descriptor.class_version.clone(),
            );
            if classes.insert(key.clone(), descriptor).is_some() {
                return Err(PointClassRegistryError::DuplicateClassDescriptor {
                    class_id: key.0,
                    class_version: key.1,
                });
            }
        }

        let mut bindings = BTreeMap::new();
        for binding in catalog.bindings {
            if !valid_identifier(&binding.point_id, 128) {
                return Err(PointClassRegistryError::InvalidPointId);
            }
            if !valid_identifier(&binding.source_id, 128) {
                return Err(PointClassRegistryError::InvalidSourceId);
            }
            let class_key = (binding.class_id.clone(), binding.class_version.clone());
            if !classes.contains_key(&class_key) {
                return Err(PointClassRegistryError::UnknownPointClass {
                    class_id: class_key.0,
                    class_version: class_key.1,
                });
            }
            let point_id = binding.point_id.clone();
            if bindings.insert(point_id.clone(), binding).is_some() {
                return Err(PointClassRegistryError::DuplicatePointBinding { point_id });
            }
        }

        Ok(Self {
            generation: catalog.generation,
            classes,
            bindings,
        })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn class_count(&self) -> usize {
        self.classes.len()
    }

    pub fn binding_count(&self) -> usize {
        self.bindings.len()
    }

    /// Iterate the canonical Point catalog from the verified Station Artifact.
    /// BTreeMap ordering makes pagination deterministic across reads of the
    /// same immutable registry. Values contain no credentials or live samples.
    pub fn point_bindings(&self) -> impl Iterator<Item = &ManifestPointClassBinding> {
        self.bindings.values()
    }

    /// Look up one Point's trusted immutable Artifact binding.
    pub fn point_binding(&self, point_id: &str) -> Option<&ManifestPointClassBinding> {
        self.bindings.get(point_id)
    }

    /// Resolve class from trusted Manifest binding, never from Worker payload.
    pub fn resolve_sample(
        &self,
        sample: &WorkerSampleV2,
    ) -> Result<&PointClassDescriptor, PointClassRegistryError> {
        sample
            .validate()
            .map_err(PointClassRegistryError::InvalidWorkerSample)?;
        if sample.generation != self.generation {
            return Err(PointClassRegistryError::GenerationMismatch {
                expected: self.generation,
                actual: sample.generation,
            });
        }
        let binding = self.bindings.get(&sample.point_id).ok_or_else(|| {
            PointClassRegistryError::UnknownPoint {
                point_id: sample.point_id.clone(),
            }
        })?;
        if binding.source_id != sample.source_id {
            return Err(PointClassRegistryError::SourceBindingMismatch {
                point_id: sample.point_id.clone(),
            });
        }
        self.classes
            .get(&(binding.class_id.clone(), binding.class_version.clone()))
            .ok_or_else(|| PointClassRegistryError::UnknownPointClass {
                class_id: binding.class_id.clone(),
                class_version: binding.class_version.clone(),
            })
    }
}

/// Station-wide provenance shared by all Worker Manifests that belong to one
/// installed Station generation. Artifact IDs remain per immutable Worker
/// Manifest; they are deliberately not collapsed into one synthetic ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationPointCatalogIdentity {
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationCatalogPointBinding {
    pub point_id: String,
    pub source_id: String,
    pub class_id: String,
    pub class_version: String,
    pub driver_instance_id: String,
    pub artifact_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationPointCatalogError {
    EmptyWorkerCatalog,
    InvalidIdentity,
    WorkerIdentityMismatch,
    WorkerGenerationMismatch,
    DuplicateDriverInstance,
    DuplicateArtifact,
    DuplicatePoint(String),
    InvalidPage,
}

/// Immutable merged catalog assembled only from signature-verified resolver
/// outputs. It rejects cross-project/station/generation mixtures and preserves
/// each Point's Worker Manifest provenance for audit and AI context.
#[derive(Clone, Debug)]
pub struct VerifiedStationPointCatalog {
    identity: StationPointCatalogIdentity,
    bindings: BTreeMap<String, StationCatalogPointBinding>,
}

impl VerifiedStationPointCatalog {
    pub fn from_verified_worker_registries(
        workers: Vec<(
            crate::host_control::VerifiedStationArtifactIdentity,
            PointClassRegistry,
        )>,
    ) -> Result<Self, StationPointCatalogError> {
        if workers.is_empty() {
            return Err(StationPointCatalogError::EmptyWorkerCatalog);
        }

        let first = &workers[0].0;
        if first.installation_id.trim().is_empty()
            || first.project_id.trim().is_empty()
            || first.station_id.trim().is_empty()
            || first.generation == 0
        {
            return Err(StationPointCatalogError::InvalidIdentity);
        }
        let identity = StationPointCatalogIdentity {
            installation_id: first.installation_id.clone(),
            project_id: first.project_id.clone(),
            station_id: first.station_id.clone(),
            generation: first.generation,
        };

        let mut driver_instances = std::collections::BTreeSet::new();
        let mut artifacts = std::collections::BTreeSet::new();
        let mut bindings = BTreeMap::new();
        for (worker_identity, registry) in workers {
            if worker_identity.installation_id != identity.installation_id
                || worker_identity.project_id != identity.project_id
                || worker_identity.station_id != identity.station_id
            {
                return Err(StationPointCatalogError::WorkerIdentityMismatch);
            }
            if worker_identity.generation != identity.generation
                || registry.generation() != identity.generation
            {
                return Err(StationPointCatalogError::WorkerGenerationMismatch);
            }
            if worker_identity.driver_instance_id.trim().is_empty()
                || worker_identity.artifact_id.trim().is_empty()
            {
                return Err(StationPointCatalogError::InvalidIdentity);
            }
            if !driver_instances.insert(worker_identity.driver_instance_id.clone()) {
                return Err(StationPointCatalogError::DuplicateDriverInstance);
            }
            if !artifacts.insert(worker_identity.artifact_id.clone()) {
                return Err(StationPointCatalogError::DuplicateArtifact);
            }

            for binding in registry.point_bindings() {
                let point = StationCatalogPointBinding {
                    point_id: binding.point_id.clone(),
                    source_id: binding.source_id.clone(),
                    class_id: binding.class_id.clone(),
                    class_version: binding.class_version.clone(),
                    driver_instance_id: worker_identity.driver_instance_id.clone(),
                    artifact_id: worker_identity.artifact_id.clone(),
                };
                let point_id = point.point_id.clone();
                if bindings.insert(point_id.clone(), point).is_some() {
                    return Err(StationPointCatalogError::DuplicatePoint(point_id));
                }
            }
        }

        Ok(Self { identity, bindings })
    }

    pub fn identity(&self) -> &StationPointCatalogIdentity {
        &self.identity
    }

    pub fn point_count(&self) -> usize {
        self.bindings.len()
    }

    pub fn point_binding(&self, point_id: &str) -> Option<&StationCatalogPointBinding> {
        self.bindings.get(point_id)
    }

    /// Deterministic bounded page. The offset is a catalog cursor, not a
    /// Station point limit; callers continue until the returned page is short.
    pub fn point_bindings_page(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<&StationCatalogPointBinding>, StationPointCatalogError> {
        if limit == 0 || limit > 4_096 || offset > self.bindings.len() {
            return Err(StationPointCatalogError::InvalidPage);
        }
        Ok(self.bindings.values().skip(offset).take(limit).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point_freshness::{PointSamplingPolicy, SequenceSemantics};
    use crate::point_value_v2::{
        SourceQuality, SourceTimestampBasis, SourceTimestampQuality, POINT_VALUE_V2_SCHEMA_VERSION,
    };
    use serde_json::Value;

    fn descriptor() -> PointClassDescriptor {
        PointClassDescriptor {
            class_id: "avic:periodic-analog".to_owned(),
            class_version: "1.0.0".to_owned(),
            sequence_semantics: SequenceSemantics::MonotonicOnly,
            sampling: PointSamplingPolicy::Periodic {
                expected_interval_ns: 1_000,
                allowed_jitter_ns: 100,
                missed_intervals: 2,
                max_retry_budget_ns: 100,
                at_risk_window_ns: 300,
                emits_every_interval: false,
            },
        }
    }

    fn binding() -> ManifestPointClassBinding {
        ManifestPointClassBinding {
            point_id: "ahu.supply.temp".to_owned(),
            source_id: "worker:bacnet-01".to_owned(),
            class_id: "avic:periodic-analog".to_owned(),
            class_version: "1.0.0".to_owned(),
        }
    }

    fn catalog() -> StationManifestPointClassCatalog {
        StationManifestPointClassCatalog {
            generation: 7,
            classes: vec![descriptor()],
            bindings: vec![binding()],
        }
    }

    fn sample() -> WorkerSampleV2 {
        WorkerSampleV2 {
            point_id: "ahu.supply.temp".to_owned(),
            value: Value::from(21.5),
            source_quality: SourceQuality::Good,
            source_status: None,
            source_timestamp_ns: None,
            source_timestamp_basis: SourceTimestampBasis::NotProvided,
            source_timestamp_precision_ns: None,
            source_timestamp_quality: SourceTimestampQuality::Missing,
            native_source_sequence: Some(0),
            source_id: "worker:bacnet-01".to_owned(),
            generation: 7,
            point_sequence: 1,
            schema_version: POINT_VALUE_V2_SCHEMA_VERSION,
        }
    }

    #[test]
    fn exposes_deterministic_read_only_point_catalog_from_verified_manifest() {
        let mut value = catalog();
        let mut second = binding();
        second.point_id = "ahu.return.temp".to_owned();
        value.bindings.push(second);
        let registry = PointClassRegistry::load_after_manifest_verification(value).unwrap();

        let point_ids: Vec<&str> = registry
            .point_bindings()
            .map(|binding| binding.point_id.as_str())
            .collect();
        assert_eq!(point_ids, vec!["ahu.return.temp", "ahu.supply.temp"]);
        assert_eq!(
            registry.point_binding("ahu.supply.temp").unwrap().source_id,
            "worker:bacnet-01"
        );
        assert!(registry.point_binding("ahu.unknown").is_none());
    }

    #[test]
    fn resolves_point_class_from_manifest_binding() {
        let registry = PointClassRegistry::load_after_manifest_verification(catalog()).unwrap();
        let resolved = registry.resolve_sample(&sample()).unwrap();
        assert_eq!(resolved.class_id, "avic:periodic-analog");
        assert_eq!(resolved.class_version, "1.0.0");
        assert_eq!(registry.generation(), 7);
        assert_eq!(registry.class_count(), 1);
        assert_eq!(registry.binding_count(), 1);
    }

    #[test]
    fn rejects_zero_manifest_generation() {
        let mut value = catalog();
        value.generation = 0;
        assert_eq!(
            PointClassRegistry::load_after_manifest_verification(value).unwrap_err(),
            PointClassRegistryError::InvalidManifestGeneration
        );
    }

    #[test]
    fn rejects_invalid_descriptor_before_registration() {
        let mut value = catalog();
        value.classes[0].class_id = " ".to_owned();
        assert!(matches!(
            PointClassRegistry::load_after_manifest_verification(value),
            Err(PointClassRegistryError::InvalidClassDescriptor { .. })
        ));
    }

    #[test]
    fn rejects_duplicate_class_id_and_version() {
        let mut value = catalog();
        value.classes.push(descriptor());
        assert!(matches!(
            PointClassRegistry::load_after_manifest_verification(value),
            Err(PointClassRegistryError::DuplicateClassDescriptor { .. })
        ));
    }

    #[test]
    fn permits_multiple_immutable_versions_of_same_class_id() {
        let mut value = catalog();
        let mut next = descriptor();
        next.class_version = "2.0.0".to_owned();
        value.classes.push(next);
        value.bindings[0].class_version = "2.0.0".to_owned();
        let registry = PointClassRegistry::load_after_manifest_verification(value).unwrap();
        assert_eq!(registry.class_count(), 2);
        assert_eq!(
            registry.resolve_sample(&sample()).unwrap().class_version,
            "2.0.0"
        );
    }

    #[test]
    fn rejects_binding_to_unknown_class_or_version() {
        let mut value = catalog();
        value.bindings[0].class_version = "9.9.9".to_owned();
        assert!(matches!(
            PointClassRegistry::load_after_manifest_verification(value),
            Err(PointClassRegistryError::UnknownPointClass { .. })
        ));
    }

    #[test]
    fn rejects_duplicate_point_binding() {
        let mut value = catalog();
        value.bindings.push(binding());
        assert!(matches!(
            PointClassRegistry::load_after_manifest_verification(value),
            Err(PointClassRegistryError::DuplicatePointBinding { .. })
        ));
    }

    #[test]
    fn rejects_invalid_binding_identity() {
        let mut value = catalog();
        value.bindings[0].point_id = " ".to_owned();
        assert_eq!(
            PointClassRegistry::load_after_manifest_verification(value).unwrap_err(),
            PointClassRegistryError::InvalidPointId
        );
    }

    #[test]
    fn rejects_unknown_point_without_default_class_fallback() {
        let registry = PointClassRegistry::load_after_manifest_verification(catalog()).unwrap();
        let mut value = sample();
        value.point_id = "ahu.return.temp".to_owned();
        assert_eq!(
            registry.resolve_sample(&value).unwrap_err(),
            PointClassRegistryError::UnknownPoint {
                point_id: "ahu.return.temp".to_owned()
            }
        );
    }

    #[test]
    fn rejects_source_binding_mismatch() {
        let registry = PointClassRegistry::load_after_manifest_verification(catalog()).unwrap();
        let mut value = sample();
        value.source_id = "worker:modbus-02".to_owned();
        assert_eq!(
            registry.resolve_sample(&value).unwrap_err(),
            PointClassRegistryError::SourceBindingMismatch {
                point_id: "ahu.supply.temp".to_owned()
            }
        );
    }

    #[test]
    fn rejects_old_or_future_generation_sample() {
        let registry = PointClassRegistry::load_after_manifest_verification(catalog()).unwrap();
        let mut value = sample();
        value.generation = 6;
        assert_eq!(
            registry.resolve_sample(&value).unwrap_err(),
            PointClassRegistryError::GenerationMismatch {
                expected: 7,
                actual: 6
            }
        );
    }

    #[test]
    fn rejects_invalid_worker_sample_before_binding_resolution() {
        let registry = PointClassRegistry::load_after_manifest_verification(catalog()).unwrap();
        let mut value = sample();
        value.point_sequence = 0;
        assert!(matches!(
            registry.resolve_sample(&value),
            Err(PointClassRegistryError::InvalidWorkerSample(
                WorkerSampleV2Error::InvalidPointSequence
            ))
        ));
    }

    fn verified_identity(
        driver: &str,
        artifact: &str,
        generation: u64,
    ) -> crate::host_control::VerifiedStationArtifactIdentity {
        crate::host_control::VerifiedStationArtifactIdentity {
            installation_id: "install-a".into(),
            project_id: "project-a".into(),
            station_id: "station-a".into(),
            driver_instance_id: driver.into(),
            artifact_id: artifact.into(),
            generation,
        }
    }

    fn registry_for(generation: u64, point_id: &str, source_id: &str) -> PointClassRegistry {
        PointClassRegistry::load_after_manifest_verification(StationManifestPointClassCatalog {
            generation,
            classes: vec![descriptor()],
            bindings: vec![ManifestPointClassBinding {
                point_id: point_id.into(),
                source_id: source_id.into(),
                class_id: "avic:periodic-analog".into(),
                class_version: "1.0.0".into(),
            }],
        })
        .unwrap()
    }

    #[test]
    fn station_catalog_merges_workers_and_preserves_manifest_provenance() {
        let catalog = VerifiedStationPointCatalog::from_verified_worker_registries(vec![
            (
                verified_identity("bacnet-1", "manifest-bacnet", 7),
                registry_for(7, "ahu.supply.temp", "worker:bacnet-1"),
            ),
            (
                verified_identity("modbus-1", "manifest-modbus", 7),
                registry_for(7, "itp.pump.speed", "worker:modbus-1"),
            ),
        ])
        .unwrap();

        assert_eq!(catalog.point_count(), 2);
        assert_eq!(catalog.identity().station_id, "station-a");
        let page = catalog.point_bindings_page(0, 1).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].point_id, "ahu.supply.temp");
        assert_eq!(page[0].driver_instance_id, "bacnet-1");
        assert_eq!(page[0].artifact_id, "manifest-bacnet");
        assert_eq!(
            catalog.point_bindings_page(1, 10).unwrap()[0].point_id,
            "itp.pump.speed"
        );
    }

    #[test]
    fn station_catalog_rejects_cross_station_project_and_generation() {
        let mut wrong_station = verified_identity("modbus-1", "manifest-modbus", 7);
        wrong_station.station_id = "station-other".into();
        assert_eq!(
            VerifiedStationPointCatalog::from_verified_worker_registries(vec![
                (
                    verified_identity("bacnet-1", "manifest-bacnet", 7),
                    registry_for(7, "p1", "worker:bacnet-1")
                ),
                (wrong_station, registry_for(7, "p2", "worker:modbus-1")),
            ])
            .unwrap_err(),
            StationPointCatalogError::WorkerIdentityMismatch
        );

        assert_eq!(
            VerifiedStationPointCatalog::from_verified_worker_registries(vec![
                (
                    verified_identity("bacnet-1", "manifest-bacnet", 7),
                    registry_for(7, "p1", "worker:bacnet-1")
                ),
                (
                    verified_identity("modbus-1", "manifest-modbus", 8),
                    registry_for(8, "p2", "worker:modbus-1")
                ),
            ])
            .unwrap_err(),
            StationPointCatalogError::WorkerGenerationMismatch
        );
    }

    #[test]
    fn station_catalog_rejects_duplicate_points_and_worker_identity() {
        assert_eq!(
            VerifiedStationPointCatalog::from_verified_worker_registries(vec![
                (
                    verified_identity("bacnet-1", "manifest-bacnet", 7),
                    registry_for(7, "same.point", "worker:bacnet-1")
                ),
                (
                    verified_identity("modbus-1", "manifest-modbus", 7),
                    registry_for(7, "same.point", "worker:modbus-1")
                ),
            ])
            .unwrap_err(),
            StationPointCatalogError::DuplicatePoint("same.point".into())
        );
        assert_eq!(
            VerifiedStationPointCatalog::from_verified_worker_registries(vec![
                (
                    verified_identity("bacnet-1", "manifest-a", 7),
                    registry_for(7, "p1", "worker:bacnet-1")
                ),
                (
                    verified_identity("bacnet-1", "manifest-b", 7),
                    registry_for(7, "p2", "worker:bacnet-1")
                ),
            ])
            .unwrap_err(),
            StationPointCatalogError::DuplicateDriverInstance
        );
    }

    #[test]
    fn station_catalog_pages_are_bounded_and_deterministic() {
        let catalog = VerifiedStationPointCatalog::from_verified_worker_registries(vec![(
            verified_identity("bacnet-1", "manifest-bacnet", 7),
            registry_for(7, "p1", "worker:bacnet-1"),
        )])
        .unwrap();
        assert_eq!(
            catalog.point_bindings_page(0, 0).unwrap_err(),
            StationPointCatalogError::InvalidPage
        );
        assert_eq!(
            catalog.point_bindings_page(0, 4_097).unwrap_err(),
            StationPointCatalogError::InvalidPage
        );
        assert_eq!(
            catalog.point_bindings_page(2, 1).unwrap_err(),
            StationPointCatalogError::InvalidPage
        );
    }
}

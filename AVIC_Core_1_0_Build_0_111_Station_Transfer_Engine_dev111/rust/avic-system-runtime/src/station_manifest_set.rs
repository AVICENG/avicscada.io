//! Station-wide aggregation of individually verified Worker Manifests.
//!
//! A Station deployment may contain multiple immutable Worker Manifests. This
//! registry binds them to one Installation/Project/Station/Artifact Generation
//! and rejects mixed scope, mixed generation, duplicate Worker ownership, and
//! duplicate Point IDs. Inputs MUST originate from TrustedManifestResolver;
//! this module does not perform signature verification itself.

use crate::host_control::{ResolvedPointManifest, VerifiedStationArtifactIdentity};
use std::collections::BTreeMap;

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
}

#[derive(Clone, Debug)]
pub struct VerifiedStationManifestSet {
    scope: StationDeploymentScope,
    manifests: BTreeMap<String, StationManifestRecord>,
    points: BTreeMap<String, StationPointSource>,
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
        })
    }

    /// Add one resolver-produced Manifest atomically. No partial records are
    /// inserted if any identity, generation, or point uniqueness check fails.
    pub fn register_verified_manifest(
        &mut self,
        resolved: &ResolvedPointManifest,
    ) -> Result<(), StationManifestSetError> {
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

    pub fn scope(&self) -> &StationDeploymentScope {
        &self.scope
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

    pub fn manifests(&self) -> impl Iterator<Item = &StationManifestRecord> {
        self.manifests.values()
    }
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
            artifact_generation: 7,
            protocol: DriverProtocol::BacnetIp,
            source_id: format!("worker:{driver}"),
            point_ids: points.iter().map(|point| (*point).to_owned()).collect(),
            point_bindings: Value::Null,
            fbd_input_bindings: Vec::<FbdInputBinding>::new(),
            serial_config: None,
        }
    }

    #[test]
    fn aggregates_multiple_workers_into_one_station_catalog() {
        let mut set = VerifiedStationManifestSet::new(scope()).unwrap();
        set.register_verified_manifest(&manifest("bacnet-1", "manifest-a", &["ahu.sat", "ahu.rat"]))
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
            set.point_sources().map(|point| point.point_id.as_str()).collect::<Vec<_>>(),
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
}

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Immutable fingerprint of one exact, verified Station Worker-Manifest set.
/// This digest binds deployment contents; it does not replace signature checks.
#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkerPointAllowlist {
    source_id: String,
    point_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationDeploymentIdentity {
    installation_id: String,
    project_id: String,
    station_id: String,
    generation: u64,
    station_artifact_id: Option<String>,
    manifest_set_sha256: [u8; 32],
    manifest_count: usize,
    point_count: usize,
    worker_point_allowlists: BTreeMap<String, WorkerPointAllowlist>,
}

impl StationDeploymentIdentity {
    pub(crate) fn from_verified_manifest_set<'a, I>(
        installation_id: &str,
        project_id: &str,
        station_id: &str,
        generation: u64,
        manifests: I,
        manifest_count: usize,
        point_count: usize,
    ) -> Self
    where
        I: IntoIterator<Item = (&'a str, &'a str, &'a str, &'a str, &'a [String])>,
    {
        let mut hasher = Sha256::new();
        hasher.update(b"AVIC-STATION-DEPLOYMENT-IDENTITY-V1");
        hash_field(&mut hasher, installation_id.as_bytes());
        hash_field(&mut hasher, project_id.as_bytes());
        hash_field(&mut hasher, station_id.as_bytes());
        hasher.update(generation.to_be_bytes());
        hasher.update((manifest_count as u64).to_be_bytes());
        hasher.update((point_count as u64).to_be_bytes());
        let mut worker_point_allowlists = BTreeMap::new();
        for (driver_id, manifest_id, manifest_sha256, source_id, point_ids) in manifests {
            hash_field(&mut hasher, driver_id.as_bytes());
            hash_field(&mut hasher, manifest_id.as_bytes());
            hash_field(&mut hasher, manifest_sha256.as_bytes());
            hash_field(&mut hasher, source_id.as_bytes());
            hasher.update((point_ids.len() as u64).to_be_bytes());
            for point_id in point_ids {
                hash_field(&mut hasher, point_id.as_bytes());
            }
            worker_point_allowlists.insert(
                driver_id.to_owned(),
                WorkerPointAllowlist {
                    source_id: source_id.to_owned(),
                    point_ids: point_ids.to_vec(),
                },
            );
        }
        Self {
            installation_id: installation_id.to_owned(),
            project_id: project_id.to_owned(),
            station_id: station_id.to_owned(),
            generation,
            station_artifact_id: None,
            manifest_set_sha256: hasher.finalize().into(),
            manifest_count,
            point_count,
            worker_point_allowlists,
        }
    }

    pub fn installation_id(&self) -> &str {
        &self.installation_id
    }
    pub fn project_id(&self) -> &str {
        &self.project_id
    }
    pub fn station_id(&self) -> &str {
        &self.station_id
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Exact FBD Station Artifact ID authenticated by the signed deployment envelope.
    /// None means this identity only fingerprints the verified Worker manifest set.
    pub fn station_artifact_id(&self) -> Option<&str> {
        self.station_artifact_id.as_deref()
    }

    /// Bind an Artifact ID only after the caller has verified the signed envelope
    /// and matched its Worker-manifest fingerprint to this exact identity.
    pub(crate) fn with_verified_station_artifact_id(&self, artifact_id: &str) -> Option<Self> {
        if !artifact_id.starts_with("sta-")
            || artifact_id.len() != 68
            || !artifact_id[4..]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || self
                .station_artifact_id
                .as_deref()
                .is_some_and(|current| current != artifact_id)
        {
            return None;
        }
        let mut identity = self.clone();
        identity.station_artifact_id = Some(artifact_id.to_owned());
        Some(identity)
    }

    pub fn manifest_set_sha256(&self) -> &[u8; 32] {
        &self.manifest_set_sha256
    }
    pub fn manifest_count(&self) -> usize {
        self.manifest_count
    }
    pub fn point_count(&self) -> usize {
        self.point_count
    }

    /// Return the immutable source and point allowlist sealed from the exact
    /// verified Worker manifest for this Station driver instance.
    pub fn worker_point_allowlist(&self, driver_instance_id: &str) -> Option<(&str, &[String])> {
        self.worker_point_allowlists
            .get(driver_instance_id)
            .map(|entry| (entry.source_id.as_str(), entry.point_ids.as_slice()))
    }
}

fn hash_field(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_binds_exact_manifest_hashes_and_scope() {
        let points = vec!["ahu.sat".to_owned(), "ahu.rat".to_owned()];
        let make = |hash: &str, station: &str| {
            StationDeploymentIdentity::from_verified_manifest_set(
                "install-a",
                "project-a",
                station,
                7,
                [(
                    "bacnet-1",
                    "manifest-a",
                    hash,
                    "source-a",
                    points.as_slice(),
                )],
                1,
                2,
            )
        };
        let identity = make(&"a".repeat(64), "station-a");
        assert_eq!(
            identity.worker_point_allowlist("bacnet-1"),
            Some(("source-a", points.as_slice()))
        );
        assert_ne!(identity, make(&"b".repeat(64), "station-a"));
        assert_ne!(
            make(&"a".repeat(64), "station-a"),
            make(&"a".repeat(64), "station-b")
        );
    }
}

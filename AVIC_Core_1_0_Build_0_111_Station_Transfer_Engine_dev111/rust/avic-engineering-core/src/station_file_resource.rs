//! Canonical Station-owned file resources.
//!
//! Niagara File Manager resources belong to the Station configuration/resource
//! namespace. BACnet Atomic File is only a protocol projection of these records;
//! it must not become a second source of truth or accept filesystem paths from
//! remote peers.
use serde::{Deserialize, Serialize};

pub const STATION_FILE_RESOURCE_SCHEMA_VERSION: u16 = 1;
pub const MAX_STATION_FILE_ID_BYTES: usize = 128;
pub const MAX_STATION_FILE_NAME_BYTES: usize = 255;
pub const MAX_STATION_FILE_ORD_BYTES: usize = 512;
// The manifest stores JSON snapshots with bounded expansion for Vec<u8>.
pub const MAX_STATION_FILE_CONTENT_BYTES: usize = 6 * 1024 * 1024;
pub const MAX_STATION_FILE_MIME_BYTES: usize = 128;

fn valid_token(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationFileResource {
    pub schema_version: u16,
    pub station_id: String,
    /// Fencing generation of the Station configuration that owns this resource.
    pub station_generation: u64,
    /// Stable Station-local identity; never derived from a path or BACnet object ID.
    pub file_id: String,
    /// Niagara-compatible Station Ord used by File Manager projections.
    pub file_ord: String,
    pub name: String,
    pub mime_type: String,
    pub revision: u64,
    pub read_only: bool,
    /// Canonical content bytes. Protocol adapters may expose stream/record views,
    /// but only this Station resource is authoritative.
    pub content: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationFileResourceError {
    InvalidSchema,
    InvalidIdentity,
    InvalidName,
    InvalidMimeType,
    InvalidRevision,
    ContentTooLarge,
}

impl StationFileResource {
    pub fn validate(&self) -> Result<(), StationFileResourceError> {
        if self.schema_version != STATION_FILE_RESOURCE_SCHEMA_VERSION {
            return Err(StationFileResourceError::InvalidSchema);
        }
        if !valid_token(&self.station_id, MAX_STATION_FILE_ID_BYTES)
            || !valid_token(&self.file_id, MAX_STATION_FILE_ID_BYTES)
            || self.station_generation == 0
        {
            return Err(StationFileResourceError::InvalidIdentity);
        }
        if self.file_ord.trim().is_empty() || self.file_ord.len() > MAX_STATION_FILE_ORD_BYTES {
            return Err(StationFileResourceError::InvalidName);
        }
        if self.name.trim().is_empty() || self.name.len() > MAX_STATION_FILE_NAME_BYTES {
            return Err(StationFileResourceError::InvalidName);
        }
        if !valid_token(&self.mime_type, MAX_STATION_FILE_MIME_BYTES)
            || !self.mime_type.contains('/')
        {
            return Err(StationFileResourceError::InvalidMimeType);
        }
        if self.revision == 0 {
            return Err(StationFileResourceError::InvalidRevision);
        }
        if self.content.len() > MAX_STATION_FILE_CONTENT_BYTES {
            return Err(StationFileResourceError::ContentTooLarge);
        }
        Ok(())
    }

    /// Revision-fenced replacement. Identity, Station generation and access
    /// policy are immutable across a content update.
    pub fn replace_content(
        &self,
        expected_revision: u64,
        content: Vec<u8>,
    ) -> Result<Self, StationFileResourceError> {
        self.validate()?;
        if self.revision != expected_revision {
            return Err(StationFileResourceError::InvalidRevision);
        }
        if self.read_only {
            return Err(StationFileResourceError::InvalidRevision);
        }
        if content.len() > MAX_STATION_FILE_CONTENT_BYTES {
            return Err(StationFileResourceError::ContentTooLarge);
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(StationFileResourceError::InvalidRevision)?;
        let mut next = self.clone();
        next.revision = revision;
        next.content = content;
        Ok(next)
    }
}

/// Durable per-resource store backed by the same immutable manifest/CAS
/// primitive used by the engineering configuration store. Each Station/file
/// identity has its own manifest namespace, so no peer-controlled path is used.
#[derive(Clone, Debug)]
pub struct StationFileResourceStore {
    root: std::path::PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationFileResourceStoreError {
    InvalidResource(StationFileResourceError),
    NotFound,
    AlreadyExists,
    StaleGeneration { expected: u64, actual: u64 },
    Transaction(String),
    Corrupt(String),
}

impl StationFileResourceStore {
    pub fn open(
        root: impl Into<std::path::PathBuf>,
    ) -> Result<Self, StationFileResourceStoreError> {
        let root = root.into();
        std::fs::create_dir_all(&root)
            .map_err(|error| StationFileResourceStoreError::Transaction(error.to_string()))?;
        if !std::fs::metadata(&root)
            .map_err(|error| StationFileResourceStoreError::Transaction(error.to_string()))?
            .is_dir()
        {
            return Err(StationFileResourceStoreError::Transaction(
                "Station file resource root is not a directory".into(),
            ));
        }
        Ok(Self { root })
    }

    fn hex_component(value: &str) -> String {
        use std::fmt::Write as _;
        let mut encoded = String::with_capacity(value.len() * 2);
        for byte in value.as_bytes() {
            let _ = write!(encoded, "{byte:02x}");
        }
        encoded
    }

    fn decode_hex_component(value: &str) -> Option<String> {
        if value.is_empty() || !value.len().is_multiple_of(2) {
            return None;
        }
        let bytes = value
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let high = (pair[0] as char).to_digit(16)?;
                let low = (pair[1] as char).to_digit(16)?;
                Some(((high << 4) | low) as u8)
            })
            .collect::<Option<Vec<_>>>()?;
        String::from_utf8(bytes).ok()
    }

    fn resource_store(
        &self,
        station_id: &str,
        file_id: &str,
    ) -> Result<crate::transaction_manifest::TransactionManifestStore, StationFileResourceStoreError>
    {
        if !valid_token(station_id, MAX_STATION_FILE_ID_BYTES)
            || !valid_token(file_id, MAX_STATION_FILE_ID_BYTES)
        {
            return Err(StationFileResourceStoreError::InvalidResource(
                StationFileResourceError::InvalidIdentity,
            ));
        }
        let path = self
            .root
            .join(Self::hex_component(station_id))
            .join(Self::hex_component(file_id));
        crate::transaction_manifest::TransactionManifestStore::open(path)
            .map_err(|error| StationFileResourceStoreError::Transaction(format!("{error:?}")))
    }

    pub fn create(
        &self,
        resource: &StationFileResource,
    ) -> Result<(), StationFileResourceStoreError> {
        resource
            .validate()
            .map_err(StationFileResourceStoreError::InvalidResource)?;
        let store = self.resource_store(&resource.station_id, &resource.file_id)?;
        if store
            .load_current()
            .map_err(|error| StationFileResourceStoreError::Transaction(format!("{error:?}")))?
            .is_some()
        {
            return Err(StationFileResourceStoreError::AlreadyExists);
        }
        let bytes = serde_json::to_vec(resource)
            .map_err(|error| StationFileResourceStoreError::Corrupt(error.to_string()))?;
        store
            .commit(
                &format!("revision-{}", resource.revision),
                None,
                vec![crate::transaction_manifest::ResourceSnapshot {
                    resource_id: "file".into(),
                    revision: resource.revision,
                    bytes,
                }],
            )
            .map_err(|error| StationFileResourceStoreError::Transaction(format!("{error:?}")))?;
        Ok(())
    }

    pub fn load(
        &self,
        station_id: &str,
        file_id: &str,
        expected_station_generation: u64,
    ) -> Result<StationFileResource, StationFileResourceStoreError> {
        let store = self.resource_store(station_id, file_id)?;
        let manifest = store
            .load_current()
            .map_err(|error| StationFileResourceStoreError::Transaction(format!("{error:?}")))?
            .ok_or(StationFileResourceStoreError::NotFound)?;
        let snapshot = manifest.resources.get("file").ok_or_else(|| {
            StationFileResourceStoreError::Corrupt("missing file resource".into())
        })?;
        let resource: StationFileResource = serde_json::from_slice(&snapshot.bytes)
            .map_err(|error| StationFileResourceStoreError::Corrupt(error.to_string()))?;
        resource
            .validate()
            .map_err(StationFileResourceStoreError::InvalidResource)?;
        if resource.station_id != station_id
            || resource.file_id != file_id
            || resource.revision != snapshot.revision
        {
            return Err(StationFileResourceStoreError::Corrupt(
                "Station file resource identity/revision mismatch".into(),
            ));
        }
        if resource.station_generation != expected_station_generation {
            return Err(StationFileResourceStoreError::StaleGeneration {
                expected: expected_station_generation,
                actual: resource.station_generation,
            });
        }
        Ok(resource)
    }

    /// Enumerate Station resources in stable Ord order. Only regular child
    /// directories are considered; symlinks and unrecognized entries are ignored.
    pub fn list(
        &self,
        station_id: &str,
        expected_station_generation: u64,
    ) -> Result<Vec<StationFileResource>, StationFileResourceStoreError> {
        if !valid_token(station_id, MAX_STATION_FILE_ID_BYTES) || expected_station_generation == 0 {
            return Err(StationFileResourceStoreError::InvalidResource(
                StationFileResourceError::InvalidIdentity,
            ));
        }
        let station_root = self.root.join(Self::hex_component(station_id));
        let entries = match std::fs::read_dir(&station_root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(StationFileResourceStoreError::Transaction(
                    error.to_string(),
                ))
            }
        };
        let mut resources = Vec::new();
        for entry in entries {
            let entry = entry
                .map_err(|error| StationFileResourceStoreError::Transaction(error.to_string()))?;
            let file_type = entry
                .file_type()
                .map_err(|error| StationFileResourceStoreError::Transaction(error.to_string()))?;
            if !file_type.is_dir() {
                continue;
            }
            let encoded = entry.file_name().to_string_lossy().into_owned();
            let Some(file_id) = Self::decode_hex_component(&encoded) else {
                continue;
            };
            match self.load(station_id, &file_id, expected_station_generation) {
                Ok(resource) => resources.push(resource),
                Err(StationFileResourceStoreError::NotFound) => continue,
                Err(error) => return Err(error),
            }
        }
        resources.sort_by(|left, right| left.file_ord.cmp(&right.file_ord));
        Ok(resources)
    }

    pub fn replace_content(
        &self,
        station_id: &str,
        file_id: &str,
        expected_station_generation: u64,
        expected_revision: u64,
        content: Vec<u8>,
    ) -> Result<StationFileResource, StationFileResourceStoreError> {
        let store = self.resource_store(station_id, file_id)?;
        let manifest = store
            .load_current()
            .map_err(|error| StationFileResourceStoreError::Transaction(format!("{error:?}")))?
            .ok_or(StationFileResourceStoreError::NotFound)?;
        let snapshot = manifest.resources.get("file").ok_or_else(|| {
            StationFileResourceStoreError::Corrupt("missing file resource".into())
        })?;
        let current: StationFileResource = serde_json::from_slice(&snapshot.bytes)
            .map_err(|error| StationFileResourceStoreError::Corrupt(error.to_string()))?;
        current
            .validate()
            .map_err(StationFileResourceStoreError::InvalidResource)?;
        if current.station_id != station_id
            || current.file_id != file_id
            || current.revision != snapshot.revision
        {
            return Err(StationFileResourceStoreError::Corrupt(
                "Station file resource identity/revision mismatch".into(),
            ));
        }
        if current.station_generation != expected_station_generation {
            return Err(StationFileResourceStoreError::StaleGeneration {
                expected: expected_station_generation,
                actual: current.station_generation,
            });
        }
        let next = current
            .replace_content(expected_revision, content)
            .map_err(StationFileResourceStoreError::InvalidResource)?;
        let bytes = serde_json::to_vec(&next)
            .map_err(|error| StationFileResourceStoreError::Corrupt(error.to_string()))?;
        store
            .commit(
                &format!("revision-{}", next.revision),
                Some(&manifest.transaction_id),
                vec![crate::transaction_manifest::ResourceSnapshot {
                    resource_id: "file".into(),
                    revision: next.revision,
                    bytes,
                }],
            )
            .map_err(|error| StationFileResourceStoreError::Transaction(format!("{error:?}")))?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> StationFileResource {
        StationFileResource {
            schema_version: STATION_FILE_RESOURCE_SCHEMA_VERSION,
            station_id: "station-1".into(),
            station_generation: 7,
            file_id: "file-1".into(),
            file_ord: "station:files/file-1".into(),
            name: "controller-backup.bin".into(),
            mime_type: "application/octet-stream".into(),
            revision: 1,
            read_only: false,
            content: vec![1, 2, 3],
        }
    }

    #[test]
    fn validates_and_revision_fences_content_replacement() {
        let resource = fixture();
        resource.validate().unwrap();
        let updated = resource.replace_content(1, vec![4, 5]).unwrap();
        assert_eq!(updated.revision, 2);
        assert_eq!(updated.content, vec![4, 5]);
        assert_eq!(resource.revision, 1);
        assert_eq!(
            resource.replace_content(2, vec![9]),
            Err(StationFileResourceError::InvalidRevision)
        );
    }

    #[test]
    fn rejects_invalid_station_generation_and_oversized_content() {
        let mut resource = fixture();
        resource.station_generation = 0;
        assert_eq!(
            resource.validate(),
            Err(StationFileResourceError::InvalidIdentity)
        );
        let mut resource = fixture();
        resource.content = vec![0; MAX_STATION_FILE_CONTENT_BYTES + 1];
        assert_eq!(
            resource.validate(),
            Err(StationFileResourceError::ContentTooLarge)
        );
    }

    #[test]
    fn durable_store_reopens_and_enforces_station_generation_and_revision() {
        let root = std::env::temp_dir().join(format!(
            "avic-station-file-resource-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = StationFileResourceStore::open(&root).unwrap();
        let resource = fixture();
        store.create(&resource).unwrap();
        assert_eq!(
            store.create(&resource),
            Err(StationFileResourceStoreError::AlreadyExists)
        );
        let reopened = StationFileResourceStore::open(&root).unwrap();
        assert_eq!(reopened.load("station-1", "file-1", 7).unwrap(), resource);
        let listed = reopened.list("station-1", 7).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].file_ord, "station:files/file-1");
        assert_eq!(
            reopened.load("station-1", "file-1", 8),
            Err(StationFileResourceStoreError::StaleGeneration {
                expected: 8,
                actual: 7
            })
        );
        let updated = reopened
            .replace_content("station-1", "file-1", 7, 1, vec![7, 8, 9])
            .unwrap();
        assert_eq!(updated.revision, 2);
        assert_eq!(reopened.load("station-1", "file-1", 7).unwrap(), updated);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn read_only_resource_cannot_be_replaced() {
        let mut resource = fixture();
        resource.read_only = true;
        assert_eq!(
            resource.replace_content(1, vec![8]),
            Err(StationFileResourceError::InvalidRevision)
        );
    }
}

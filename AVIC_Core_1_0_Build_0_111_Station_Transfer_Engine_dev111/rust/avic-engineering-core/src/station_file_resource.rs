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
pub const MAX_STATION_FILE_CONTENT_BYTES: usize = 16 * 1024 * 1024;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> StationFileResource {
        StationFileResource {
            schema_version: STATION_FILE_RESOURCE_SCHEMA_VERSION,
            station_id: "station-1".into(),
            station_generation: 7,
            file_id: "file-1".into(),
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
        assert_eq!(resource.validate(), Err(StationFileResourceError::InvalidIdentity));
        let mut resource = fixture();
        resource.content = vec![0; MAX_STATION_FILE_CONTENT_BYTES + 1];
        assert_eq!(resource.validate(), Err(StationFileResourceError::ContentTooLarge));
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

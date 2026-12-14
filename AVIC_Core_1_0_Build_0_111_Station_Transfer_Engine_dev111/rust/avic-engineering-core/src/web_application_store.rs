//! Durable, revisioned Web Application document store.
//!
//! The store shares the Project/Station OS lock so a page write cannot race a
//! canonical engineering transaction. Point/Graphic/Asset references are
//! resolved by the caller from the same committed generation and supplied as
//! PageValidationContext. Runtime values are never persisted here.

use crate::web_application::{
    PageValidationContext, PublishedPageSnapshot, WebApplicationDocument, WebApplicationError,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const STORE_SCHEMA: u16 = 1;
const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebApplicationRevisionRecord {
    pub station_id: String,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub actor: String,
    pub document_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebApplicationStoreError {
    InvalidActor,
    InvalidIdentity,
    NotFound(String),
    AlreadyExists(String),
    Conflict { expected: u64, actual: u64 },
    InvalidDocument(WebApplicationError),
    CorruptStore(String),
    Io(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicationPointer {
    pub station_id: String,
    pub page_id: String,
    pub publication_revision: u64,
    pub snapshot_sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicationEnvelope {
    schema_version: u16,
    actor: String,
    snapshot: PublishedPageSnapshot,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicationTombstone {
    schema_version: u16,
    station_id: String,
    page_id: String,
    disabled_publication_revision: u64,
    actor: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RevisionEnvelope {
    schema_version: u16,
    station_id: String,
    revision: u64,
    parent_revision: Option<u64>,
    actor: String,
    document: Vec<u8>,
}

struct SharedProjectLock(File);
impl SharedProjectLock {
    fn acquire(root: &Path) -> Result<Self, WebApplicationStoreError> {
        fs::create_dir_all(root).map_err(io_error)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(".avic-project-store.lock"))
            .map_err(io_error)?;
        file.lock_exclusive().map_err(io_error)?;
        Ok(Self(file))
    }
}
impl Drop for SharedProjectLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

#[derive(Clone, Debug)]
pub struct DurableWebApplicationStore {
    root: PathBuf,
}
impl DurableWebApplicationStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, WebApplicationStoreError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(io_error)?;
        if !fs::metadata(&root).map_err(io_error)?.is_dir() {
            return Err(WebApplicationStoreError::Io(
                "store path is not a directory".into(),
            ));
        }
        Ok(Self { root })
    }

    fn key(value: &str) -> String {
        let mut output = String::with_capacity(value.len() * 2);
        for byte in value.as_bytes() {
            use std::fmt::Write as _;
            let _ = write!(output, "{byte:02x}");
        }
        output
    }
    fn current_path(&self, station_id: &str) -> PathBuf {
        self.root
            .join(format!("{}.webapp.current.json", Self::key(station_id)))
    }
    fn revision_path(&self, station_id: &str, revision: u64) -> PathBuf {
        self.root.join(format!(
            "{}.webapp.rev-{revision}.json",
            Self::key(station_id)
        ))
    }
    fn publication_pointer_path(&self, station_id: &str, page_id: &str) -> PathBuf {
        self.root.join(format!(
            "{}.{}.published.current.json",
            Self::key(station_id),
            Self::key(page_id)
        ))
    }
    fn publication_revision_path(&self, station_id: &str, page_id: &str, revision: u64) -> PathBuf {
        self.root.join(format!(
            "{}.{}.published.rev-{revision}.json",
            Self::key(station_id),
            Self::key(page_id)
        ))
    }

    fn publication_tombstone_path(&self, station_id: &str, page_id: &str) -> PathBuf {
        self.root.join(format!(
            "{}.{}.published.disabled.json",
            Self::key(station_id),
            Self::key(page_id)
        ))
    }

    pub fn load(
        &self,
        station_id: &str,
        context: &PageValidationContext,
    ) -> Result<WebApplicationDocument, WebApplicationStoreError> {
        let _lock = SharedProjectLock::acquire(&self.root)?;
        let bytes = read_limited(&self.current_path(station_id), MAX_DOCUMENT_BYTES)?;
        let document: WebApplicationDocument = serde_json::from_slice(&bytes)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        if document.station_id != station_id {
            return Err(WebApplicationStoreError::InvalidIdentity);
        }
        document
            .validate(context)
            .map_err(WebApplicationStoreError::InvalidDocument)?;
        Ok(document)
    }

    /// Create revision 1. Existing station Web Application data is never replaced.
    pub fn create(
        &self,
        document: WebApplicationDocument,
        actor: &str,
        context: &PageValidationContext,
    ) -> Result<WebApplicationRevisionRecord, WebApplicationStoreError> {
        validate_actor(actor)?;
        if document.revision != 1 {
            return Err(WebApplicationStoreError::Conflict {
                expected: 1,
                actual: document.revision,
            });
        }
        document
            .validate(context)
            .map_err(WebApplicationStoreError::InvalidDocument)?;
        let _lock = SharedProjectLock::acquire(&self.root)?;
        let current = self.current_path(&document.station_id);
        if current.exists() {
            return Err(WebApplicationStoreError::AlreadyExists(
                current.display().to_string(),
            ));
        }
        self.commit(document, None, actor)
    }

    /// Compare-and-swap update. The caller must pass the canonical reference
    /// context read from the same committed Project/Station generation.
    pub fn save(
        &self,
        document: WebApplicationDocument,
        expected_revision: u64,
        actor: &str,
        context: &PageValidationContext,
    ) -> Result<WebApplicationRevisionRecord, WebApplicationStoreError> {
        validate_actor(actor)?;
        let _lock = SharedProjectLock::acquire(&self.root)?;
        let current_path = self.current_path(&document.station_id);
        let current_bytes = read_limited(&current_path, MAX_DOCUMENT_BYTES)?;
        let current: WebApplicationDocument = serde_json::from_slice(&current_bytes)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        if current.revision != expected_revision {
            return Err(WebApplicationStoreError::Conflict {
                expected: expected_revision,
                actual: current.revision,
            });
        }
        let next = current
            .revision
            .checked_add(1)
            .ok_or_else(|| WebApplicationStoreError::CorruptStore("revision exhausted".into()))?;
        if document.revision != next {
            return Err(WebApplicationStoreError::Conflict {
                expected: next,
                actual: document.revision,
            });
        }
        if current.station_id != document.station_id || context.station_id != document.station_id {
            return Err(WebApplicationStoreError::InvalidIdentity);
        }
        document
            .validate(context)
            .map_err(WebApplicationStoreError::InvalidDocument)?;
        self.commit(document, Some(current.revision), actor)
    }

    /// Publish an already validated, immutable page snapshot. Publication
    /// revisions advance with CAS; an older editor cannot replace a newer
    /// publication. The snapshot digest is verified before it is persisted.
    pub fn publish(
        &self,
        snapshot: PublishedPageSnapshot,
        expected_publication_revision: u64,
        actor: &str,
    ) -> Result<PublicationPointer, WebApplicationStoreError> {
        validate_actor(actor)?;
        let _lock = SharedProjectLock::acquire(&self.root)?;
        self.publish_locked(snapshot, expected_publication_revision, actor)
    }

    fn publish_locked(
        &self,
        snapshot: PublishedPageSnapshot,
        expected_publication_revision: u64,
        actor: &str,
    ) -> Result<PublicationPointer, WebApplicationStoreError> {
        let pointer_path = self.publication_pointer_path(&snapshot.station_id, &snapshot.page_id);
        let actual_revision = if pointer_path.exists() {
            self.read_publication_pointer(&snapshot.station_id, &snapshot.page_id)?
                .publication_revision
        } else {
            0
        };
        if actual_revision != expected_publication_revision {
            return Err(WebApplicationStoreError::Conflict {
                expected: expected_publication_revision,
                actual: actual_revision,
            });
        }
        let next_revision = actual_revision.checked_add(1).ok_or_else(|| {
            WebApplicationStoreError::CorruptStore("publication revision exhausted".into())
        })?;
        if snapshot.publication_revision != next_revision
            || snapshot.station_id.trim().is_empty()
            || snapshot.page_id.trim().is_empty()
        {
            return Err(WebApplicationStoreError::InvalidIdentity);
        }
        if !snapshot
            .verify()
            .map_err(WebApplicationStoreError::InvalidDocument)?
        {
            return Err(WebApplicationStoreError::CorruptStore(
                "published snapshot digest verification failed".into(),
            ));
        }
        let revision_path =
            self.publication_revision_path(&snapshot.station_id, &snapshot.page_id, next_revision);
        if revision_path.exists() {
            return Err(WebApplicationStoreError::AlreadyExists(
                revision_path.display().to_string(),
            ));
        }
        let envelope = PublicationEnvelope {
            schema_version: STORE_SCHEMA,
            actor: actor.to_owned(),
            snapshot: snapshot.clone(),
        };
        let bytes = serde_json::to_vec(&envelope)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        if bytes.len() > MAX_DOCUMENT_BYTES + 8 * 1024 * 1024 {
            return Err(WebApplicationStoreError::CorruptStore(
                "published snapshot exceeds size limit".into(),
            ));
        }
        atomic_replace(&revision_path, &bytes)?;
        let pointer = PublicationPointer {
            station_id: snapshot.station_id,
            page_id: snapshot.page_id,
            publication_revision: next_revision,
            snapshot_sha256: snapshot.sha256,
        };
        let pointer_bytes = serde_json::to_vec(&pointer)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        atomic_replace(&pointer_path, &pointer_bytes)?;
        Ok(pointer)
    }

    /// Unpublish with compare-and-swap. Historical immutable snapshots remain
    /// available for rollback; the tombstone disables only the exact current
    /// publication revision. A later successful publish advances the pointer
    /// and automatically makes that newer revision active.
    pub fn unpublish(
        &self,
        station_id: &str,
        page_id: &str,
        expected_publication_revision: u64,
        actor: &str,
    ) -> Result<PublicationPointer, WebApplicationStoreError> {
        validate_actor(actor)?;
        let _lock = SharedProjectLock::acquire(&self.root)?;
        let pointer = self.read_publication_pointer(station_id, page_id)?;
        if pointer.publication_revision != expected_publication_revision {
            return Err(WebApplicationStoreError::Conflict {
                expected: expected_publication_revision,
                actual: pointer.publication_revision,
            });
        }
        let tombstone = PublicationTombstone {
            schema_version: STORE_SCHEMA,
            station_id: station_id.to_owned(),
            page_id: page_id.to_owned(),
            disabled_publication_revision: pointer.publication_revision,
            actor: actor.to_owned(),
        };
        let bytes = serde_json::to_vec(&tombstone)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        atomic_replace(
            &self.publication_tombstone_path(station_id, page_id),
            &bytes,
        )?;
        Ok(pointer)
    }

    /// Resolve only the current immutable publication. A missing, mismatched,
    /// disabled, or modified snapshot fails closed.
    pub fn resolve_published(
        &self,
        station_id: &str,
        page_id: &str,
    ) -> Result<PublishedPageSnapshot, WebApplicationStoreError> {
        let _lock = SharedProjectLock::acquire(&self.root)?;
        let pointer = self.read_publication_pointer(station_id, page_id)?;
        let tombstone_path = self.publication_tombstone_path(station_id, page_id);
        if tombstone_path.exists() {
            let bytes = read_limited(&tombstone_path, 16 * 1024)?;
            let tombstone: PublicationTombstone = serde_json::from_slice(&bytes)
                .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
            if tombstone.schema_version != STORE_SCHEMA
                || tombstone.station_id != station_id
                || tombstone.page_id != page_id
                || tombstone.disabled_publication_revision == 0
                || tombstone.actor.trim().is_empty()
            {
                return Err(WebApplicationStoreError::CorruptStore(
                    "publication tombstone identity is invalid".into(),
                ));
            }
            if tombstone.disabled_publication_revision == pointer.publication_revision {
                return Err(WebApplicationStoreError::NotFound(format!(
                    "published page {station_id}/{page_id} is unpublished"
                )));
            }
        }
        let path =
            self.publication_revision_path(station_id, page_id, pointer.publication_revision);
        let bytes = read_limited(&path, MAX_DOCUMENT_BYTES + 8 * 1024 * 1024)?;
        let envelope: PublicationEnvelope = serde_json::from_slice(&bytes)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        let snapshot = envelope.snapshot;
        if envelope.schema_version != STORE_SCHEMA
            || envelope.actor.trim().is_empty()
            || snapshot.station_id != station_id
            || snapshot.page_id != page_id
            || snapshot.publication_revision != pointer.publication_revision
            || snapshot.sha256 != pointer.snapshot_sha256
            || !snapshot
                .verify()
                .map_err(WebApplicationStoreError::InvalidDocument)?
        {
            return Err(WebApplicationStoreError::CorruptStore(
                "published snapshot identity or digest mismatch".into(),
            ));
        }
        Ok(snapshot)
    }

    /// Roll back by publishing the selected historical content as a NEW
    /// publication revision. The currently published pointer never moves
    /// backwards, and the historical snapshot remains immutable.
    pub fn rollback_publication(
        &self,
        station_id: &str,
        page_id: &str,
        target_revision: u64,
        expected_current_revision: u64,
        actor: &str,
    ) -> Result<PublicationPointer, WebApplicationStoreError> {
        validate_actor(actor)?;
        let _lock = SharedProjectLock::acquire(&self.root)?;
        let current = self.read_publication_pointer(station_id, page_id)?;
        if current.publication_revision != expected_current_revision {
            return Err(WebApplicationStoreError::Conflict {
                expected: expected_current_revision,
                actual: current.publication_revision,
            });
        }
        if target_revision == 0 || target_revision >= current.publication_revision {
            return Err(WebApplicationStoreError::InvalidIdentity);
        }
        let target_path = self.publication_revision_path(station_id, page_id, target_revision);
        let target_bytes = read_limited(&target_path, MAX_DOCUMENT_BYTES + 8 * 1024 * 1024)?;
        let target: PublicationEnvelope = serde_json::from_slice(&target_bytes)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        if target.schema_version != STORE_SCHEMA
            || target.snapshot.station_id != station_id
            || target.snapshot.page_id != page_id
            || target.snapshot.publication_revision != target_revision
            || !target
                .snapshot
                .verify()
                .map_err(WebApplicationStoreError::InvalidDocument)?
        {
            return Err(WebApplicationStoreError::CorruptStore(
                "rollback target snapshot is invalid".into(),
            ));
        }
        let next_revision = current.publication_revision.checked_add(1).ok_or_else(|| {
            WebApplicationStoreError::CorruptStore("publication revision exhausted".into())
        })?;
        let republished = PublishedPageSnapshot::build(
            station_id,
            page_id,
            next_revision,
            target.snapshot.source_page_revision,
            target.snapshot.page,
            target.snapshot.graphics,
        )
        .map_err(WebApplicationStoreError::InvalidDocument)?;
        self.publish_locked(republished, expected_current_revision, actor)
    }

    fn read_publication_pointer(
        &self,
        station_id: &str,
        page_id: &str,
    ) -> Result<PublicationPointer, WebApplicationStoreError> {
        let path = self.publication_pointer_path(station_id, page_id);
        let bytes = read_limited(&path, 16 * 1024)?;
        let pointer: PublicationPointer = serde_json::from_slice(&bytes)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        if pointer.station_id != station_id
            || pointer.page_id != page_id
            || pointer.publication_revision == 0
            || pointer.snapshot_sha256.len() != 64
        {
            return Err(WebApplicationStoreError::CorruptStore(
                "published pointer identity is invalid".into(),
            ));
        }
        Ok(pointer)
    }

    fn commit(
        &self,
        document: WebApplicationDocument,
        parent_revision: Option<u64>,
        actor: &str,
    ) -> Result<WebApplicationRevisionRecord, WebApplicationStoreError> {
        if document.station_id.trim().is_empty() {
            return Err(WebApplicationStoreError::InvalidIdentity);
        }
        let bytes = serde_json::to_vec(&document)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        if bytes.len() > MAX_DOCUMENT_BYTES {
            return Err(WebApplicationStoreError::CorruptStore(
                "Web Application document exceeds size limit".into(),
            ));
        }
        let envelope = RevisionEnvelope {
            schema_version: STORE_SCHEMA,
            station_id: document.station_id.clone(),
            revision: document.revision,
            parent_revision,
            actor: actor.to_owned(),
            document: bytes.clone(),
        };
        let envelope_bytes = serde_json::to_vec(&envelope)
            .map_err(|error| WebApplicationStoreError::CorruptStore(error.to_string()))?;
        let revision_path = self.revision_path(&document.station_id, document.revision);
        if revision_path.exists() {
            return Err(WebApplicationStoreError::AlreadyExists(
                revision_path.display().to_string(),
            ));
        }
        atomic_replace(&revision_path, &envelope_bytes)?;
        atomic_replace(&self.current_path(&document.station_id), &bytes)?;
        Ok(WebApplicationRevisionRecord {
            station_id: document.station_id,
            revision: document.revision,
            parent_revision,
            actor: actor.to_owned(),
            document_bytes: bytes.len(),
        })
    }
}

fn validate_actor(actor: &str) -> Result<(), WebApplicationStoreError> {
    if actor.trim().is_empty() || actor.len() > 256 || actor.chars().any(char::is_control) {
        Err(WebApplicationStoreError::InvalidActor)
    } else {
        Ok(())
    }
}
fn read_limited(path: &Path, max: usize) -> Result<Vec<u8>, WebApplicationStoreError> {
    let metadata = fs::metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            WebApplicationStoreError::NotFound(path.display().to_string())
        } else {
            io_error(error)
        }
    })?;
    if metadata.len() > max as u64 {
        return Err(WebApplicationStoreError::CorruptStore(
            "document exceeds size limit".into(),
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)
        .map_err(io_error)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > max {
        return Err(WebApplicationStoreError::CorruptStore(
            "document exceeds size limit".into(),
        ));
    }
    Ok(bytes)
}
fn io_error(error: std::io::Error) -> WebApplicationStoreError {
    WebApplicationStoreError::Io(error.to_string())
}
fn atomic_replace(target: &Path, bytes: &[u8]) -> Result<(), WebApplicationStoreError> {
    let parent = target
        .parent()
        .ok_or_else(|| WebApplicationStoreError::Io("target has no parent".into()))?;
    let name = target
        .file_name()
        .ok_or_else(|| WebApplicationStoreError::Io("target has no filename".into()))?
        .to_string_lossy();
    let mut allocated = None;
    for _ in 0..32 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), sequence));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => {
                allocated = Some((temp, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error(error)),
        }
    }
    let (temp, mut file) = allocated
        .ok_or_else(|| WebApplicationStoreError::Io("temporary file allocation failed".into()))?;
    let result = (|| {
        file.write_all(bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        replace_file(&temp, target)?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(unix)]
fn replace_file(source: &Path, target: &Path) -> Result<(), WebApplicationStoreError> {
    fs::rename(source, target).map_err(io_error)
}
#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> Result<(), WebApplicationStoreError> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let from: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io_error(std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}
#[cfg(not(any(unix, windows)))]
fn replace_file(_source: &Path, _target: &Path) -> Result<(), WebApplicationStoreError> {
    Err(WebApplicationStoreError::Io(
        "atomic replace unsupported".into(),
    ))
}
#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), WebApplicationStoreError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(io_error)
}
#[cfg(windows)]
fn sync_directory(_path: &Path) -> Result<(), WebApplicationStoreError> {
    Ok(())
}
#[cfg(not(any(unix, windows)))]
fn sync_directory(_path: &Path) -> Result<(), WebApplicationStoreError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_application::{
        PageElement, PageElementKind, PageValidationContext, WebApplicationDocument, WebPageNode,
        WebPageNodeKind, WEB_APPLICATION_SCHEMA_VERSION,
    };
    use std::collections::BTreeSet;

    fn context() -> PageValidationContext {
        PageValidationContext {
            station_id: "station-1".into(),
            point_ids: BTreeSet::from(["point-1".into()]),
            graphic_document_ids: BTreeSet::new(),
            asset_ids: BTreeSet::new(),
        }
    }
    fn document(revision: u64, title: &str) -> WebApplicationDocument {
        WebApplicationDocument {
            schema_version: WEB_APPLICATION_SCHEMA_VERSION,
            station_id: "station-1".into(),
            revision,
            nodes: vec![
                WebPageNode {
                    id: "site-1".into(),
                    station_id: "station-1".into(),
                    parent_id: None,
                    kind: WebPageNodeKind::Site,
                    name: "Operator".into(),
                    slug: None,
                    revision: 1,
                    page: None,
                },
                WebPageNode {
                    id: "page-1".into(),
                    station_id: "station-1".into(),
                    parent_id: Some("site-1".into()),
                    kind: WebPageNodeKind::Page,
                    name: title.into(),
                    slug: Some("overview".into()),
                    revision,
                    page: Some(crate::web_application::PageDocument {
                        title: title.into(),
                        width: 1280,
                        height: 720,
                        elements: vec![PageElement {
                            id: "value-1".into(),
                            kind: PageElementKind::PointValue,
                            x: 10,
                            y: 10,
                            width: 120,
                            height: 40,
                            text: None,
                            point_id: Some("point-1".into()),
                            graphic_document_id: None,
                            asset_id: None,
                            href: None,
                        }],
                        graphic_document_ids: vec![],
                    }),
                },
            ],
        }
    }

    #[test]
    fn creates_loads_and_advances_immutable_revision_history() {
        let temp = tempfile::tempdir().unwrap();
        let store = DurableWebApplicationStore::open(temp.path()).unwrap();
        let created = store
            .create(document(1, "Overview"), "engineer-1", &context())
            .unwrap();
        assert_eq!(created.revision, 1);
        assert_eq!(
            store.load("station-1", &context()).unwrap(),
            document(1, "Overview")
        );
        let saved = store
            .save(document(2, "Updated"), 1, "engineer-1", &context())
            .unwrap();
        assert_eq!(saved.parent_revision, Some(1));
        assert_eq!(
            store.load("station-1", &context()).unwrap(),
            document(2, "Updated")
        );
        assert!(store.revision_path("station-1", 1).exists());
        assert!(store.revision_path("station-1", 2).exists());
    }

    #[test]
    fn compare_and_swap_rejects_stale_editor() {
        let temp = tempfile::tempdir().unwrap();
        let store = DurableWebApplicationStore::open(temp.path()).unwrap();
        store
            .create(document(1, "Overview"), "engineer-1", &context())
            .unwrap();
        assert_eq!(
            store.save(document(2, "Lost update"), 0, "engineer-2", &context()),
            Err(WebApplicationStoreError::Conflict {
                expected: 0,
                actual: 1
            })
        );
    }

    #[test]
    fn rejects_unknown_point_binding_before_persisting() {
        let temp = tempfile::tempdir().unwrap();
        let store = DurableWebApplicationStore::open(temp.path()).unwrap();
        let mut proposed = document(1, "Overview");
        proposed.nodes[1].page.as_mut().unwrap().elements[0].point_id =
            Some("not-in-station".into());
        assert!(matches!(
            store.create(proposed, "engineer-1", &context()),
            Err(WebApplicationStoreError::InvalidDocument(_))
        ));
    }

    #[test]
    fn publishes_immutable_snapshot_and_resolves_current_revision() {
        let temp = tempfile::tempdir().unwrap();
        let store = DurableWebApplicationStore::open(temp.path()).unwrap();
        let page = document(1, "Operator Overview").nodes[1]
            .page
            .clone()
            .unwrap();
        let snapshot =
            PublishedPageSnapshot::build("station-1", "page-1", 1, 1, page, vec![]).unwrap();
        let pointer = store.publish(snapshot, 0, "engineer-1").unwrap();
        assert_eq!(pointer.publication_revision, 1);
        let resolved = store.resolve_published("station-1", "page-1").unwrap();
        assert_eq!(resolved.publication_revision, 1);
        assert_eq!(resolved.page.title, "Operator Overview");
    }

    #[test]
    fn unpublish_disables_current_revision_without_deleting_history() {
        let temp = tempfile::tempdir().unwrap();
        let store = DurableWebApplicationStore::open(temp.path()).unwrap();
        let first = PublishedPageSnapshot::build(
            "station-1",
            "page-1",
            1,
            1,
            document(1, "First").nodes[1].page.clone().unwrap(),
            vec![],
        )
        .unwrap();
        store.publish(first, 0, "engineer-1").unwrap();

        let disabled = store
            .unpublish("station-1", "page-1", 1, "engineer-1")
            .unwrap();
        assert_eq!(disabled.publication_revision, 1);
        assert!(matches!(
            store.resolve_published("station-1", "page-1"),
            Err(WebApplicationStoreError::NotFound(_))
        ));
        assert!(store
            .publication_revision_path("station-1", "page-1", 1)
            .exists());

        let second = PublishedPageSnapshot::build(
            "station-1",
            "page-1",
            2,
            1,
            document(1, "Republished").nodes[1].page.clone().unwrap(),
            vec![],
        )
        .unwrap();
        store.publish(second, 1, "engineer-2").unwrap();
        assert_eq!(
            store
                .resolve_published("station-1", "page-1")
                .unwrap()
                .page
                .title,
            "Republished"
        );
    }

    #[test]
    fn unpublish_rejects_stale_publication_revision() {
        let temp = tempfile::tempdir().unwrap();
        let store = DurableWebApplicationStore::open(temp.path()).unwrap();
        let first = PublishedPageSnapshot::build(
            "station-1",
            "page-1",
            1,
            1,
            document(1, "First").nodes[1].page.clone().unwrap(),
            vec![],
        )
        .unwrap();
        store.publish(first, 0, "engineer-1").unwrap();
        assert_eq!(
            store.unpublish("station-1", "page-1", 0, "engineer-2"),
            Err(WebApplicationStoreError::Conflict {
                expected: 0,
                actual: 1
            })
        );
        assert_eq!(
            store
                .resolve_published("station-1", "page-1")
                .unwrap()
                .page
                .title,
            "First"
        );
    }

    #[test]
    fn rollback_creates_a_new_publication_revision_without_mutating_history() {
        let temp = tempfile::tempdir().unwrap();
        let store = DurableWebApplicationStore::open(temp.path()).unwrap();
        let first = PublishedPageSnapshot::build(
            "station-1",
            "page-1",
            1,
            1,
            document(1, "First").nodes[1].page.clone().unwrap(),
            vec![],
        )
        .unwrap();
        store.publish(first, 0, "engineer-1").unwrap();
        let second = PublishedPageSnapshot::build(
            "station-1",
            "page-1",
            2,
            2,
            document(2, "Second").nodes[1].page.clone().unwrap(),
            vec![],
        )
        .unwrap();
        store.publish(second, 1, "engineer-1").unwrap();

        let rollback = store
            .rollback_publication("station-1", "page-1", 1, 2, "engineer-2")
            .unwrap();
        assert_eq!(rollback.publication_revision, 3);
        let resolved = store.resolve_published("station-1", "page-1").unwrap();
        assert_eq!(resolved.publication_revision, 3);
        assert_eq!(resolved.page.title, "First");
        assert!(store
            .publication_revision_path("station-1", "page-1", 1)
            .exists());
        assert!(store
            .publication_revision_path("station-1", "page-1", 2)
            .exists());
        assert!(store
            .publication_revision_path("station-1", "page-1", 3)
            .exists());
    }
}

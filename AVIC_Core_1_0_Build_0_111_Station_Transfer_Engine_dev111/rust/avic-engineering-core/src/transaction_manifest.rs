//! Single-pointer multi-resource transaction journal for engineering configuration.
//!
//! The manifest contains the complete immutable byte snapshots for one logical
//! transaction. Readers resolve the committed state only through CURRENT. An
//! orphan manifest is never visible. This module is deliberately isolated until
//! Project, Station and Binding readers are migrated to this resolver.
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const SCHEMA_VERSION: u16 = 1;
const MAX_MANIFEST_BYTES: u64 = 128 * 1024 * 1024;
const MAX_RESOURCE_BYTES: usize = 32 * 1024 * 1024;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceSnapshot {
    pub resource_id: String,
    pub revision: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransactionManifest {
    pub schema_version: u16,
    pub transaction_id: String,
    pub parent_transaction_id: Option<String>,
    pub resources: BTreeMap<String, ResourceSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitPointer {
    pub schema_version: u16,
    pub transaction_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransactionStoreError {
    InvalidId,
    EmptyTransaction,
    DuplicateResource(String),
    ResourceTooLarge(String),
    Conflict {
        expected: Option<String>,
        actual: Option<String>,
    },
    NotFound(String),
    Corrupt(String),
    Io(String),
}

struct StoreLock(File);
impl StoreLock {
    fn acquire(root: &Path) -> Result<Self, TransactionStoreError> {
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
impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

#[derive(Clone, Debug)]
pub struct TransactionManifestStore {
    root: PathBuf,
}
impl TransactionManifestStore {
    pub fn root_dir(&self) -> &Path {
        &self.root
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Self, TransactionStoreError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(io_error)?;
        if !fs::metadata(&root).map_err(io_error)?.is_dir() {
            return Err(TransactionStoreError::Io(
                "transaction root is not a directory".into(),
            ));
        }
        Ok(Self { root })
    }

    fn manifest_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("transaction-{id}.manifest.json"))
    }
    fn pointer_path(&self) -> PathBuf {
        self.root.join("configuration.current.json")
    }

    fn read_pointer_unlocked(&self) -> Result<Option<CommitPointer>, TransactionStoreError> {
        let path = self.pointer_path();
        let mut bytes = Vec::new();
        match File::open(path) {
            Ok(mut file) => file.read_to_end(&mut bytes).map_err(io_error)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(error)),
        };
        let pointer: CommitPointer = serde_json::from_slice(&bytes)
            .map_err(|error| TransactionStoreError::Corrupt(error.to_string()))?;
        if pointer.schema_version != SCHEMA_VERSION || !valid_id(&pointer.transaction_id) {
            return Err(TransactionStoreError::Corrupt(
                "invalid commit pointer".into(),
            ));
        }
        Ok(Some(pointer))
    }

    fn read_manifest_unlocked(
        &self,
        id: &str,
    ) -> Result<TransactionManifest, TransactionStoreError> {
        if !valid_id(id) {
            return Err(TransactionStoreError::InvalidId);
        }
        let path = self.manifest_path(id);
        let metadata = fs::metadata(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                TransactionStoreError::NotFound(id.to_owned())
            } else {
                io_error(error)
            }
        })?;
        if metadata.len() > MAX_MANIFEST_BYTES {
            return Err(TransactionStoreError::Corrupt(
                "manifest exceeds size limit".into(),
            ));
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        File::open(path)
            .map_err(io_error)?
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        let manifest: TransactionManifest = serde_json::from_slice(&bytes)
            .map_err(|error| TransactionStoreError::Corrupt(error.to_string()))?;
        validate_manifest(&manifest)?;
        if manifest.transaction_id != id {
            return Err(TransactionStoreError::Corrupt(
                "manifest identity mismatch".into(),
            ));
        }
        Ok(manifest)
    }

    /// Publish all resource snapshots as one logical configuration generation.
    /// The caller supplies the expected current transaction for compare-and-swap.
    pub fn commit(
        &self,
        transaction_id: &str,
        expected_parent: Option<&str>,
        resources: Vec<ResourceSnapshot>,
    ) -> Result<CommitPointer, TransactionStoreError> {
        if !valid_id(transaction_id) || expected_parent.is_some_and(|id| !valid_id(id)) {
            return Err(TransactionStoreError::InvalidId);
        }
        if resources.is_empty() {
            return Err(TransactionStoreError::EmptyTransaction);
        }
        let mut map = BTreeMap::new();
        for resource in resources {
            if resource.resource_id.trim().is_empty() {
                return Err(TransactionStoreError::InvalidId);
            }
            if resource.bytes.len() > MAX_RESOURCE_BYTES {
                return Err(TransactionStoreError::ResourceTooLarge(
                    resource.resource_id,
                ));
            }
            let key = resource.resource_id.clone();
            if map.insert(key.clone(), resource).is_some() {
                return Err(TransactionStoreError::DuplicateResource(key));
            }
        }

        let _lock = StoreLock::acquire(&self.root)?;
        let current = self.read_pointer_unlocked()?;
        if let Some(pointer) = &current {
            // Never advance a pointer whose current generation cannot be resolved.
            self.read_manifest_unlocked(&pointer.transaction_id)?;
        }
        let actual_parent = current
            .as_ref()
            .map(|pointer| pointer.transaction_id.as_str());
        if actual_parent != expected_parent {
            return Err(TransactionStoreError::Conflict {
                expected: expected_parent.map(str::to_owned),
                actual: actual_parent.map(str::to_owned),
            });
        }
        let manifest = TransactionManifest {
            schema_version: SCHEMA_VERSION,
            transaction_id: transaction_id.to_owned(),
            parent_transaction_id: expected_parent.map(str::to_owned),
            resources: map,
        };
        let manifest_bytes = serde_json::to_vec(&manifest)
            .map_err(|error| TransactionStoreError::Corrupt(error.to_string()))?;
        if manifest_bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(TransactionStoreError::Corrupt(
                "manifest exceeds size limit".into(),
            ));
        }
        let manifest_path = self.manifest_path(transaction_id);
        if manifest_path.exists() {
            return Err(TransactionStoreError::Conflict {
                expected: expected_parent.map(str::to_owned),
                actual: Some(transaction_id.to_owned()),
            });
        }

        // First persist the complete immutable snapshot. Until CURRENT changes,
        // this manifest is an invisible orphan and cannot be loaded as current.
        atomic_replace_new(&manifest_path, &manifest_bytes)?;
        let pointer = CommitPointer {
            schema_version: SCHEMA_VERSION,
            transaction_id: transaction_id.to_owned(),
        };
        let pointer_bytes = serde_json::to_vec(&pointer)
            .map_err(|error| TransactionStoreError::Corrupt(error.to_string()))?;
        atomic_replace(&self.pointer_path(), &pointer_bytes)?;
        Ok(pointer)
    }

    /// Read one immutable manifest by its explicit transaction identity.
    /// This is useful to return the result of a successful commit even if a
    /// subsequent writer advances CURRENT before the caller reads it.
    pub fn load_transaction(
        &self,
        transaction_id: &str,
    ) -> Result<TransactionManifest, TransactionStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        self.read_manifest_unlocked(transaction_id)
    }

    /// Resolve exactly the committed generation. Never scans for the newest file.
    pub fn load_current(&self) -> Result<Option<TransactionManifest>, TransactionStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        let Some(pointer) = self.read_pointer_unlocked()? else {
            return Ok(None);
        };
        let manifest = self.read_manifest_unlocked(&pointer.transaction_id)?;
        if manifest
            .parent_transaction_id
            .as_deref()
            .is_some_and(|parent| !valid_id(parent))
        {
            return Err(TransactionStoreError::Corrupt(
                "invalid parent transaction id".into(),
            ));
        }
        Ok(Some(manifest))
    }

    /// Verify that the committed pointer resolves to a complete, valid manifest.
    pub fn verify(&self) -> Result<Option<CommitPointer>, TransactionStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        let Some(pointer) = self.read_pointer_unlocked()? else {
            return Ok(None);
        };
        self.read_manifest_unlocked(&pointer.transaction_id)?;
        Ok(Some(pointer))
    }
}

fn validate_manifest(manifest: &TransactionManifest) -> Result<(), TransactionStoreError> {
    if manifest.schema_version != SCHEMA_VERSION || !valid_id(&manifest.transaction_id) {
        return Err(TransactionStoreError::Corrupt(
            "invalid manifest header".into(),
        ));
    }
    if manifest
        .parent_transaction_id
        .as_deref()
        .is_some_and(|id| !valid_id(id))
    {
        return Err(TransactionStoreError::Corrupt("invalid parent id".into()));
    }
    if manifest.resources.is_empty() {
        return Err(TransactionStoreError::Corrupt(
            "manifest has no resources".into(),
        ));
    }
    for (key, resource) in &manifest.resources {
        if key != &resource.resource_id
            || key.trim().is_empty()
            || resource.bytes.len() > MAX_RESOURCE_BYTES
        {
            return Err(TransactionStoreError::Corrupt(
                "invalid resource snapshot".into(),
            ));
        }
    }
    Ok(())
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn atomic_replace(target: &Path, bytes: &[u8]) -> Result<(), TransactionStoreError> {
    atomic_write(target, bytes, false)
}
fn atomic_replace_new(target: &Path, bytes: &[u8]) -> Result<(), TransactionStoreError> {
    atomic_write(target, bytes, true)
}
fn atomic_write(
    target: &Path,
    bytes: &[u8],
    create_new: bool,
) -> Result<(), TransactionStoreError> {
    let parent = target
        .parent()
        .ok_or_else(|| TransactionStoreError::Io("missing parent".into()))?;
    let name = target
        .file_name()
        .ok_or_else(|| TransactionStoreError::Io("missing filename".into()))?
        .to_string_lossy();
    let mut selected = None;
    for _ in 0..32 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), sequence));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                selected = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error(error)),
        }
    }
    let (temporary, mut file) =
        selected.ok_or_else(|| TransactionStoreError::Io("temporary allocation failed".into()))?;
    let result = (|| {
        file.write_all(bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        if create_new && target.exists() {
            return Err(TransactionStoreError::Conflict {
                expected: None,
                actual: None,
            });
        }
        replace_file(&temporary, target)?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(unix)]
fn replace_file(source: &Path, target: &Path) -> Result<(), TransactionStoreError> {
    fs::rename(source, target).map_err(io_error)
}
#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> Result<(), TransactionStoreError> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let source_wide: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let target_wide: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    let result = unsafe {
        MoveFileExW(
            source_wide.as_ptr(),
            target_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(io_error(std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}
#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), TransactionStoreError> {
    File::open(path)
        .map_err(io_error)?
        .sync_all()
        .map_err(io_error)
}
#[cfg(windows)]
fn sync_directory(_path: &Path) -> Result<(), TransactionStoreError> {
    Ok(())
}
fn io_error(error: std::io::Error) -> TransactionStoreError {
    TransactionStoreError::Io(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn root() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "avic-transaction-manifest-{}-{nonce}",
            std::process::id()
        ))
    }
    fn resource(id: &str, revision: u64, body: &[u8]) -> ResourceSnapshot {
        ResourceSnapshot {
            resource_id: id.into(),
            revision,
            bytes: body.to_vec(),
        }
    }

    #[test]
    fn commit_pointer_resolves_complete_immutable_resource_set() {
        let root = root();
        let store = TransactionManifestStore::open(&root).unwrap();
        store
            .commit(
                "tx-1",
                None,
                vec![resource("project", 1, b"p1"), resource("station", 1, b"s1")],
            )
            .unwrap();
        let loaded = store.load_current().unwrap().unwrap();
        assert_eq!(loaded.transaction_id, "tx-1");
        assert_eq!(loaded.resources["project"].bytes, b"p1");
        assert_eq!(loaded.resources["station"].revision, 1);
        store
            .commit(
                "tx-2",
                Some("tx-1"),
                vec![
                    resource("project", 2, b"p2"),
                    resource("station", 2, b"s2"),
                    resource("bindings", 1, b"b1"),
                ],
            )
            .unwrap();
        let current = store.load_current().unwrap().unwrap();
        assert_eq!(current.transaction_id, "tx-2");
        assert_eq!(current.parent_transaction_id.as_deref(), Some("tx-1"));
        assert_eq!(current.resources.len(), 3);
        assert_eq!(store.verify().unwrap().unwrap().transaction_id, "tx-2");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_parent_cannot_publish_over_new_generation() {
        let root = root();
        let store = TransactionManifestStore::open(&root).unwrap();
        store
            .commit("tx-1", None, vec![resource("project", 1, b"p1")])
            .unwrap();
        store
            .commit("tx-2", Some("tx-1"), vec![resource("project", 2, b"p2")])
            .unwrap();
        assert!(matches!(
            store.commit("tx-3", Some("tx-1"), vec![resource("project", 3, b"p3")]),
            Err(TransactionStoreError::Conflict { .. })
        ));
        assert_eq!(
            store.load_current().unwrap().unwrap().transaction_id,
            "tx-2"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn orphan_manifest_is_not_visible_without_pointer_switch() {
        let root = root();
        let store = TransactionManifestStore::open(&root).unwrap();
        let orphan = TransactionManifest {
            schema_version: SCHEMA_VERSION,
            transaction_id: "orphan".into(),
            parent_transaction_id: None,
            resources: BTreeMap::from([("project".into(), resource("project", 1, b"uncommitted"))]),
        };
        let bytes = serde_json::to_vec(&orphan).unwrap();
        atomic_replace_new(&store.manifest_path("orphan"), &bytes).unwrap();
        assert!(store.load_current().unwrap().is_none());
        assert_eq!(store.verify().unwrap(), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn duplicate_or_oversized_resources_are_rejected_before_publication() {
        let root = root();
        let store = TransactionManifestStore::open(&root).unwrap();
        assert!(matches!(
            store.commit(
                "tx-1",
                None,
                vec![resource("x", 1, b"a"), resource("x", 2, b"b")]
            ),
            Err(TransactionStoreError::DuplicateResource(_))
        ));
        assert!(matches!(
            store.commit(
                "tx-2",
                None,
                vec![resource("x", 1, &vec![0; MAX_RESOURCE_BYTES + 1])]
            ),
            Err(TransactionStoreError::ResourceTooLarge(_))
        ));
        assert!(store.load_current().unwrap().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_committed_manifest_fails_closed() {
        let root = root();
        let store = TransactionManifestStore::open(&root).unwrap();
        store
            .commit("tx-1", None, vec![resource("project", 1, b"p1")])
            .unwrap();
        fs::remove_file(store.manifest_path("tx-1")).unwrap();
        assert!(matches!(
            store.load_current(),
            Err(TransactionStoreError::NotFound(_))
        ));
        assert!(matches!(
            store.commit("tx-2", Some("tx-1"), vec![resource("project", 2, b"p2")]),
            Err(TransactionStoreError::NotFound(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn corrupt_commit_pointer_fails_closed() {
        let root = root();
        let store = TransactionManifestStore::open(&root).unwrap();
        fs::write(store.pointer_path(), b"{not-json").unwrap();
        assert!(matches!(
            store.load_current(),
            Err(TransactionStoreError::Corrupt(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_compare_and_swap_allows_one_commit() {
        use std::sync::{Arc, Barrier};
        use std::thread;
        let root = root();
        let first = TransactionManifestStore::open(&root).unwrap();
        let second = TransactionManifestStore::open(&root).unwrap();
        first
            .commit("tx-1", None, vec![resource("project", 1, b"p1")])
            .unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let spawn = |store: TransactionManifestStore,
                     id: &'static str,
                     bytes: &'static [u8],
                     barrier: Arc<Barrier>| {
            thread::spawn(move || {
                barrier.wait();
                store.commit(id, Some("tx-1"), vec![resource("project", 2, bytes)])
            })
        };
        let a = spawn(first, "tx-2a", b"a", barrier.clone());
        let b = spawn(second, "tx-2b", b"b", barrier);
        let outcomes = [a.join().unwrap(), b.join().unwrap()];
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|result| matches!(result, Err(TransactionStoreError::Conflict { .. })))
                .count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }
}

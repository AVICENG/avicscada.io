//! Durable, Station-scoped storage for BACnet/IP peer grants.
//!
//! A replacement snapshot is checksummed and fsynced to a sibling temporary
//! file before atomic rename. The in-memory registry is published only after
//! the durable replacement succeeds. The configured path must come from
//! trusted Host/Station configuration, never from an RPC or Worker request.

use crate::bacnet_peer_registry::{BacnetPeerGrant, BacnetPeerRegistry, BacnetPeerRegistryError};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

const MAGIC: &str = "AVIC-BACNET-PEER-REGISTRY";
const VERSION: u32 = 1;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_GRANTS: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotPayload {
    station_id: String,
    station_generation: u64,
    grants: Vec<BacnetPeerGrant>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotEnvelope {
    magic: String,
    version: u32,
    payload: SnapshotPayload,
    checksum: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetPeerRegistryStoreError {
    InvalidConfiguration,
    Io {
        operation: &'static str,
        kind: io::ErrorKind,
    },
    LockUnavailable,
    NotRegularFile,
    TooLarge,
    Corrupt,
    UnsupportedVersion,
    StationMismatch,
    GenerationMismatch,
    TooManyGrants,
    Registry(BacnetPeerRegistryError),
}

impl From<BacnetPeerRegistryError> for BacnetPeerRegistryStoreError {
    fn from(value: BacnetPeerRegistryError) -> Self {
        Self::Registry(value)
    }
}
impl std::fmt::Display for BacnetPeerRegistryStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BACnet peer registry store error: {self:?}")
    }
}
impl std::error::Error for BacnetPeerRegistryStoreError {}

fn ioerr(operation: &'static str, error: io::Error) -> BacnetPeerRegistryStoreError {
    BacnetPeerRegistryStoreError::Io {
        operation,
        kind: error.kind(),
    }
}
fn digest<T: Serialize>(value: &T) -> Result<String, BacnetPeerRegistryStoreError> {
    let bytes = serde_json::to_vec(value).map_err(|_| BacnetPeerRegistryStoreError::Corrupt)?;
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}
fn lock_file(path: &Path) -> Result<File, BacnetPeerRegistryStoreError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path).map_err(|e| ioerr("open_lock", e))?;
    if !file
        .metadata()
        .map_err(|e| ioerr("lock_metadata", e))?
        .is_file()
    {
        return Err(BacnetPeerRegistryStoreError::NotRegularFile);
    }
    FileExt::try_lock_exclusive(&file)
        .map_err(|_| BacnetPeerRegistryStoreError::LockUnavailable)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|e| ioerr("secure_lock", e))?;
    }
    Ok(file)
}
fn atomic_replace(source: &Path, destination: &Path) -> Result<(), BacnetPeerRegistryStoreError> {
    #[cfg(unix)]
    {
        fs::rename(source, destination).map_err(|e| ioerr("atomic_replace", e))?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let source_w: Vec<u16> = source
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let destination_w: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::MoveFileExW(
                source_w.as_ptr(),
                destination_w.as_ptr(),
                windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING
                    | windows_sys::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            return Err(ioerr("atomic_replace", io::Error::last_os_error()));
        }
    }
    Ok(())
}

fn sync_parent(path: &Path) -> Result<(), BacnetPeerRegistryStoreError> {
    #[cfg(unix)]
    {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| ioerr("sync_parent", e))?;
    }
    #[cfg(windows)]
    let _ = path;
    Ok(())
}

/// Holds the exclusive lock for the registry's lifetime. This prevents two
/// Host processes from racing revocation/publication for one Station file.
pub struct BacnetPeerRegistryStore {
    path: PathBuf,
    station_id: String,
    generation: u64,
    _lock: File,
    registry: BacnetPeerRegistry,
    shared_registry: Arc<RwLock<BacnetPeerRegistry>>,
}

impl BacnetPeerRegistryStore {
    pub fn open(
        path: impl AsRef<Path>,
        station_id: &str,
        generation: u64,
    ) -> Result<Self, BacnetPeerRegistryStoreError> {
        let path = path.as_ref().to_path_buf();
        if !path.is_absolute() || station_id.trim().is_empty() || generation == 0 {
            return Err(BacnetPeerRegistryStoreError::InvalidConfiguration);
        }
        let parent = path
            .parent()
            .ok_or(BacnetPeerRegistryStoreError::InvalidConfiguration)?;
        fs::create_dir_all(parent).map_err(|e| ioerr("create_parent", e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = fs::symlink_metadata(parent).map_err(|e| ioerr("inspect_parent", e))?;
            if !metadata.is_dir()
                || metadata.file_type().is_symlink()
                || metadata.permissions().mode() & 0o077 != 0
            {
                return Err(BacnetPeerRegistryStoreError::Io {
                    operation: "secure_parent",
                    kind: io::ErrorKind::PermissionDenied,
                });
            }
        }
        let lock_path = path.with_extension("peer-registry.lock");
        let lock = lock_file(&lock_path)?;
        let registry = if path.exists() {
            let path_metadata =
                fs::symlink_metadata(&path).map_err(|e| ioerr("inspect_snapshot_path", e))?;
            if path_metadata.file_type().is_symlink() || !path_metadata.is_file() {
                return Err(BacnetPeerRegistryStoreError::NotRegularFile);
            }
            let mut snapshot_options = OpenOptions::new();
            snapshot_options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                snapshot_options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                snapshot_options.custom_flags(0x0020_0000);
            }
            let file = snapshot_options
                .open(&path)
                .map_err(|e| ioerr("open_snapshot", e))?;
            if !file
                .metadata()
                .map_err(|e| ioerr("snapshot_metadata", e))?
                .is_file()
            {
                return Err(BacnetPeerRegistryStoreError::NotRegularFile);
            }
            let length = file
                .metadata()
                .map_err(|e| ioerr("snapshot_length", e))?
                .len();
            if length > MAX_BYTES {
                return Err(BacnetPeerRegistryStoreError::TooLarge);
            }
            let mut bytes = Vec::with_capacity(length as usize);
            file.take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| ioerr("read_snapshot", e))?;
            let envelope: SnapshotEnvelope = serde_json::from_slice(&bytes)
                .map_err(|_| BacnetPeerRegistryStoreError::Corrupt)?;
            if envelope.magic != MAGIC {
                return Err(BacnetPeerRegistryStoreError::Corrupt);
            }
            if envelope.version != VERSION {
                return Err(BacnetPeerRegistryStoreError::UnsupportedVersion);
            }
            if envelope.payload.station_id != station_id {
                return Err(BacnetPeerRegistryStoreError::StationMismatch);
            }
            if envelope.payload.station_generation != generation {
                return Err(BacnetPeerRegistryStoreError::GenerationMismatch);
            }
            if envelope.payload.grants.len() > MAX_GRANTS {
                return Err(BacnetPeerRegistryStoreError::TooManyGrants);
            }
            if digest(&envelope.payload)? != envelope.checksum {
                return Err(BacnetPeerRegistryStoreError::Corrupt);
            }
            for grant in &envelope.payload.grants {
                if grant.station_id != station_id || grant.station_generation != generation {
                    return Err(BacnetPeerRegistryStoreError::GenerationMismatch);
                }
            }
            BacnetPeerRegistry::from_grants(envelope.payload.grants)?
        } else {
            BacnetPeerRegistry::default()
        };
        let shared_registry = Arc::new(RwLock::new(registry.clone()));
        Ok(Self {
            path,
            station_id: station_id.to_owned(),
            generation,
            _lock: lock,
            registry,
            shared_registry,
        })
    }

    pub fn registry(&self) -> &BacnetPeerRegistry {
        &self.registry
    }

    /// Clone the live registry handle for the BACnet dispatcher. Updates are
    /// published only after the durable snapshot has been replaced successfully.
    pub fn shared_registry(&self) -> Arc<RwLock<BacnetPeerRegistry>> {
        Arc::clone(&self.shared_registry)
    }

    /// Commit the complete replacement snapshot before exposing it in memory.
    pub fn replace_grants(
        &mut self,
        grants: Vec<BacnetPeerGrant>,
    ) -> Result<(), BacnetPeerRegistryStoreError> {
        if grants.len() > MAX_GRANTS {
            return Err(BacnetPeerRegistryStoreError::TooManyGrants);
        }
        if grants
            .iter()
            .any(|g| g.station_id != self.station_id || g.station_generation != self.generation)
        {
            return Err(BacnetPeerRegistryStoreError::GenerationMismatch);
        }
        let next = BacnetPeerRegistry::from_grants(grants.clone())?;
        // Lock before disk mutation so a poisoned publication lock cannot
        // leave durable and in-memory state divergent.
        let mut published =
            self.shared_registry
                .write()
                .map_err(|_| BacnetPeerRegistryStoreError::Io {
                    operation: "registry_publication_lock",
                    kind: io::ErrorKind::Other,
                })?;
        let payload = SnapshotPayload {
            station_id: self.station_id.clone(),
            station_generation: self.generation,
            grants,
        };
        let envelope = SnapshotEnvelope {
            magic: MAGIC.into(),
            version: VERSION,
            checksum: digest(&payload)?,
            payload,
        };
        let bytes =
            serde_json::to_vec(&envelope).map_err(|_| BacnetPeerRegistryStoreError::Corrupt)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(BacnetPeerRegistryStoreError::TooLarge);
        }
        let temp = self.path.with_extension("peer-registry.tmp");
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000);
        }
        if let Ok(metadata) = fs::symlink_metadata(&temp) {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(BacnetPeerRegistryStoreError::NotRegularFile);
            }
        }
        let mut file = options.open(&temp).map_err(|e| ioerr("create_temp", e))?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| ioerr("write_sync_temp", e))?;
        atomic_replace(&temp, &self.path)?;
        sync_parent(&self.path)?;
        self.registry = next.clone();
        *published = next;
        Ok(())
    }

    /// Revocation is durable before the updated immutable registry is visible.
    pub fn revoke_source_ip(
        &mut self,
        source_ip: IpAddr,
    ) -> Result<bool, BacnetPeerRegistryStoreError> {
        let mut grants = self.registry.grants();
        let Some(grant) = grants.iter_mut().find(|grant| grant.source_ip == source_ip) else {
            return Ok(false);
        };
        if grant.revoked {
            return Ok(true);
        }
        grant.revoked = true;
        self.replace_grants(grants)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_peer_registry::{BacnetPeerGrant, BacnetPeerObjectScope};
    use crate::bacnet_server_rpc::BacnetServerRpcService;

    fn private_tempdir() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        directory
    }

    fn grant() -> BacnetPeerGrant {
        BacnetPeerGrant {
            peer_id: "peer-a".into(),
            source_ip: "192.0.2.5".parse().unwrap(),
            principal_id: "bacnet:peer-a".into(),
            station_id: "station-a".into(),
            station_generation: 4,
            lease_epoch: 2,
            expires_at_ms: 99_000,
            allowed_services: vec![BacnetServerRpcService::ReadProperty],
            allowed_objects: vec![BacnetPeerObjectScope {
                object_type: 0,
                instance: 1,
            }],
            revoked: false,
        }
    }

    #[test]
    fn persists_and_recovers_grants_and_durable_revocation() {
        let dir = private_tempdir();
        let path = dir.path().join("peers.json");
        {
            let mut store = BacnetPeerRegistryStore::open(&path, "station-a", 4).unwrap();
            store.replace_grants(vec![grant()]).unwrap();
            assert!(store.revoke_source_ip(grant().source_ip).unwrap());
            assert!(store.registry().grants()[0].revoked);
        }
        let recovered = BacnetPeerRegistryStore::open(&path, "station-a", 4).unwrap();
        assert!(recovered.registry().grants()[0].revoked);
    }

    #[test]
    fn shared_registry_tracks_only_durable_replacements_and_revocations() {
        let dir = private_tempdir();
        let path = dir.path().join("peers.json");
        let mut store = BacnetPeerRegistryStore::open(&path, "station-a", 4).unwrap();
        let shared = store.shared_registry();
        assert!(shared.read().unwrap().grants().is_empty());
        store.replace_grants(vec![grant()]).unwrap();
        assert_eq!(shared.read().unwrap().grants().len(), 1);
        assert!(store.revoke_source_ip(grant().source_ip).unwrap());
        assert!(shared.read().unwrap().grants()[0].revoked);
    }

    #[test]
    fn peer_revocation_waits_for_inflight_authorized_file_transaction() {
        use std::sync::mpsc;
        use std::time::Duration;

        let dir = private_tempdir();
        let path = dir.path().join("peers.json");
        let mut store = BacnetPeerRegistryStore::open(&path, "station-a", 4).unwrap();
        store.replace_grants(vec![grant()]).unwrap();
        let shared = store.shared_registry();

        // This is the same read guard held by the AtomicWriteFile commit
        // adapter from its final authorization through durable FileStore CAS.
        let transaction_guard = shared.read().unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let source_ip = grant().source_ip;
        let revoke = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = store.revoke_source_ip(source_ip);
            finished_tx.send(result).unwrap();
        });

        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(
            finished_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "revocation must not become visible while an authorized file commit holds the read guard"
        );
        drop(transaction_guard);
        assert!(finished_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap());
        revoke.join().unwrap();

        let registry = shared.read().unwrap();
        assert!(registry.grants()[0].revoked);
        drop(registry);
        fs::remove_dir_all(dir.path()).unwrap();
    }

    #[test]
    fn refuses_wrong_station_generation_and_corrupt_snapshot() {
        let dir = private_tempdir();
        let path = dir.path().join("peers.json");
        let mut store = BacnetPeerRegistryStore::open(&path, "station-a", 4).unwrap();
        store.replace_grants(vec![grant()]).unwrap();
        drop(store);
        assert_eq!(
            BacnetPeerRegistryStore::open(&path, "station-a", 5).err(),
            Some(BacnetPeerRegistryStoreError::GenerationMismatch)
        );
        fs::write(&path, b"not-json").unwrap();
        assert_eq!(
            BacnetPeerRegistryStore::open(&path, "station-a", 4).err(),
            Some(BacnetPeerRegistryStoreError::Corrupt)
        );
    }
}

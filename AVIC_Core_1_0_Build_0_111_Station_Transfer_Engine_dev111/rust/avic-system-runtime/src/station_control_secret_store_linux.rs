//! Linux service-owned Station Control credential store.
use crate::session_auth::SessionContext;
use crate::station_control_handshake::{StationControlSecretStore, StoredStationControlCredential};
use serde::Deserialize;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

const MAX_CREDENTIAL_FILE_BYTES: u64 = 8192;

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct CredentialFile {
    schema: u32,
    key_id: String,
    context: SessionContext,
    capability_digest_hex: String,
    secret_hex: String,
}

pub struct LinuxStationControlSecretStore {
    root: File,
    root_path: PathBuf,
    owner_uid: u32,
}

impl LinuxStationControlSecretStore {
    pub fn open(root_path: impl AsRef<Path>, owner_uid: u32) -> io::Result<Self> {
        let root_path = root_path.as_ref();
        if !root_path.is_absolute()
            || root_path
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "credential root must be absolute and traversal-free",
            ));
        }
        let canonical = std::fs::canonicalize(root_path)?;
        if canonical != root_path {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential root must not traverse symlinks",
            ));
        }
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(root_path)?;
        let metadata = root.metadata()?;
        if !metadata.is_dir() || metadata.uid() != owner_uid || metadata.mode() & 0o7777 != 0o700 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential root must be service-owned mode 0700",
            ));
        }
        Ok(Self {
            root,
            root_path: canonical,
            owner_uid,
        })
    }

    /// Create one service-owned credential record. Existing IDs are never
    /// overwritten; rotation/revocation must be an explicit audited operation.
    pub fn provision(
        &self,
        key_id: &str,
        context: SessionContext,
        mut capability_digest: [u8; 32],
        mut secret: Vec<u8>,
    ) -> io::Result<()> {
        if context.validate().is_err()
            || !(32..=4096).contains(&secret.len())
            || capability_digest.iter().all(|byte| *byte == 0)
        {
            secret.zeroize();
            capability_digest.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "credential scope or material rejected",
            ));
        }
        let filename = match Self::filename(key_id) {
            Ok(value) => value,
            Err(error) => {
                secret.zeroize();
                return Err(error);
            }
        };
        let mut record = CredentialFile {
            schema: 1,
            key_id: key_id.to_owned(),
            context,
            capability_digest_hex: encode_hex(&capability_digest),
            secret_hex: encode_hex(&secret),
        };
        secret.zeroize();
        capability_digest.zeroize();
        let encoded = serde_json::to_vec(&record);
        record.secret_hex.zeroize();
        record.capability_digest_hex.zeroize();
        let mut bytes = Zeroizing::new(encoded.map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "credential serialization failed",
            )
        })?);
        if bytes.is_empty() || bytes.len() as u64 > MAX_CREDENTIAL_FILE_BYTES {
            bytes.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "credential record exceeds size limit",
            ));
        }
        let fd = unsafe {
            libc::openat(
                self.root.as_raw_fd(),
                filename.as_ptr(),
                libc::O_WRONLY
                    | libc::O_CREAT
                    | libc::O_EXCL
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
                0o600,
            )
        };
        if fd < 0 {
            bytes.zeroize();
            return Err(io::Error::last_os_error());
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let result = (|| {
            let metadata = file.metadata()?;
            if !metadata.is_file()
                || metadata.uid() != self.owner_uid
                || metadata.mode() & 0o7777 != 0o600
                || metadata.nlink() != 1
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "new credential file ownership, mode or type rejected",
                ));
            }
            file.write_all(&bytes)?;
            file.sync_all()?;
            // Persist the directory entry as well as file contents. Without
            // this, a power loss can discard the new name after provision
            // already returned success.
            self.root.sync_all()
        })();
        bytes.zeroize();
        if result.is_err() {
            // The file was created relative to the pinned directory FD; unlink
            // that exact name without following symlinks, then persist cleanup.
            unsafe {
                libc::unlinkat(self.root.as_raw_fd(), filename.as_ptr(), 0);
            }
            let _ = self.root.sync_all();
        }
        result
    }

    /// Revoke one credential by key ID. The service-owned directory FD is
    /// pinned for lookup and unlink; the opened file is checked before removal.
    /// Callers must first fence/revoke every active Station session using it.
    pub fn revoke(&self, key_id: &str) -> io::Result<()> {
        let filename = Self::filename(key_id)?;
        let fd = unsafe {
            libc::openat(
                self.root.as_raw_fd(),
                filename.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ELOOP) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "credential symlink rejected",
                ));
            }
            return Err(error);
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != self.owner_uid
            || metadata.mode() & 0o7777 != 0o600
            || metadata.nlink() != 1
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential revocation target ownership, mode, type or link count rejected",
            ));
        }
        // Directory is service-owned mode 0700 and the unlink is relative to
        // the pinned root FD, so an untrusted path cannot redirect the delete.
        let result = unsafe { libc::unlinkat(self.root.as_raw_fd(), filename.as_ptr(), 0) };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        self.root.sync_all()
    }

    fn filename(key_id: &str) -> io::Result<std::ffi::CString> {
        if key_id.is_empty()
            || key_id.len() > 96
            || !key_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            || key_id == "."
            || key_id == ".."
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid credential key ID",
            ));
        }
        std::ffi::CString::new(format!("credential-{key_id}.json"))
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid credential filename"))
    }
}

impl StationControlSecretStore for LinuxStationControlSecretStore {
    fn load(&self, key_id: &str) -> io::Result<StoredStationControlCredential> {
        let filename = Self::filename(key_id)?;
        let fd = unsafe {
            libc::openat(
                self.root.as_raw_fd(),
                filename.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ELOOP) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "credential symlink rejected",
                ));
            }
            return Err(error);
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != self.owner_uid
            || metadata.mode() & 0o7777 != 0o600
            || metadata.nlink() != 1
            || metadata.len() == 0
            || metadata.len() > MAX_CREDENTIAL_FILE_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential file ownership, mode, type, link count or size rejected",
            ));
        }
        let root_meta = self.root.metadata()?;
        let path_meta = std::fs::symlink_metadata(&self.root_path)?;
        if root_meta.dev() != path_meta.dev()
            || root_meta.ino() != path_meta.ino()
            || path_meta.file_type().is_symlink()
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential root identity changed",
            ));
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(metadata.len() as usize));
        file.take(MAX_CREDENTIAL_FILE_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_CREDENTIAL_FILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "credential file exceeds size limit",
            ));
        }
        let mut record: CredentialFile = serde_json::from_slice(&bytes).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "credential record malformed")
        })?;
        bytes.zeroize();
        if record.schema != 1 || record.key_id != key_id || record.context.validate().is_err() {
            record.secret_hex.zeroize();
            record.capability_digest_hex.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential record scope rejected",
            ));
        }
        let mut secret = match decode_hex(&record.secret_hex) {
            Ok(value) => value,
            Err(error) => {
                record.secret_hex.zeroize();
                record.capability_digest_hex.zeroize();
                return Err(error);
            }
        };
        let mut capability = match decode_hex(&record.capability_digest_hex) {
            Ok(value) => value,
            Err(error) => {
                secret.zeroize();
                record.secret_hex.zeroize();
                record.capability_digest_hex.zeroize();
                return Err(error);
            }
        };
        record.secret_hex.zeroize();
        record.capability_digest_hex.zeroize();
        if !(32..=4096).contains(&secret.len()) || capability.len() != 32 {
            secret.zeroize();
            capability.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "credential material length rejected",
            ));
        }
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&capability);
        capability.zeroize();
        let result = StoredStationControlCredential::new(
            record.key_id,
            record.context,
            digest,
            std::mem::take(&mut secret),
        );
        secret.zeroize();
        Ok(result)
    }
}

fn encode_hex(value: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(value.len() * 2);
    for byte in value {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

fn decode_hex(value: &str) -> io::Result<Vec<u8>> {
    if value.is_empty()
        || !value.len().is_multiple_of(2)
        || value.len() > 8192
        || !value.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "credential hex encoding rejected",
        ));
    }
    let digit = |b: u8| -> u8 {
        match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => 0,
        }
    };
    Ok(value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| (digit(p[0]) << 4) | digit(p[1]))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn root() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "avic-secret-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn context() -> SessionContext {
        SessionContext {
            station_id: "station-test".into(),
            worker_id: "worker-test".into(),
            driver_instance_id: "driver-test".into(),
            artifact_id: "artifact-test".into(),
            generation: 1,
            epoch: 1,
            session_id: "session-test".into(),
            lease_id: "lease-test".into(),
            control_revision: 1,
            protocol_version: 1,
        }
    }

    #[test]
    fn hex_encoding_round_trips_binary_secret_material() {
        let bytes = [0x00, 0x01, 0x7f, 0x80, 0xfe, 0xff];
        let encoded = encode_hex(&bytes);
        assert_eq!(encoded, "00017f80feff");
        assert_eq!(decode_hex(&encoded).unwrap(), bytes);
    }

    #[test]
    fn rejects_symlink_credential_file() {
        let dir = root();
        let outside = dir.with_extension("outside");
        std::fs::write(&outside, b"{}").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("credential-key.json")).unwrap();
        let store = LinuxStationControlSecretStore::open(&dir, unsafe { libc::geteuid() }).unwrap();
        assert_eq!(
            store.load("key").err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
        std::fs::remove_file(outside).unwrap();
    }

    #[test]
    fn loads_service_owned_0600_record() {
        let dir = root();
        let record = serde_json::json!({"schema":1,"key_id":"key","context":context(),
            "capability_digest_hex":"a5".repeat(32),"secret_hex":"5a".repeat(32)});
        let file = dir.join("credential-key.json");
        std::fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let store = LinuxStationControlSecretStore::open(&dir, unsafe { libc::geteuid() }).unwrap();
        let loaded = store.load("key").unwrap();
        assert_eq!(loaded.expected_context(), &context());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn provisions_create_only_0600_credential_and_loads_exact_scope() {
        let dir = root();
        let store = LinuxStationControlSecretStore::open(&dir, unsafe { libc::geteuid() }).unwrap();
        store
            .provision("key", context(), [0xa5; 32], vec![0x5a; 32])
            .unwrap();
        let metadata = std::fs::metadata(dir.join("credential-key.json")).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o7777, 0o600);
        assert_eq!(metadata.nlink(), 1);
        assert!(store
            .provision("key", context(), [0xa5; 32], vec![0x6b; 32])
            .is_err());
        let loaded = store.load("key").unwrap();
        assert_eq!(loaded.expected_context(), &context());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn revokes_only_service_owned_credential_and_persists_directory_change() {
        let dir = root();
        let store = LinuxStationControlSecretStore::open(&dir, unsafe { libc::geteuid() }).unwrap();
        store
            .provision("revoke-me", context(), [0xa5; 32], vec![0x5a; 32])
            .unwrap();
        store.revoke("revoke-me").unwrap();
        assert_eq!(
            store.load("revoke-me").err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            store.revoke("revoke-me").err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_to_revoke_symlink_target() {
        let dir = root();
        let outside = dir.with_extension("outside");
        std::fs::write(&outside, b"preserve").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("credential-link.json")).unwrap();
        let store = LinuxStationControlSecretStore::open(&dir, unsafe { libc::geteuid() }).unwrap();
        assert_eq!(
            store.revoke("link").err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(std::fs::read(&outside).unwrap(), b"preserve");
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
        std::fs::remove_file(outside).unwrap();
    }

    #[test]
    fn rejects_invalid_provisioning_material_without_creating_file() {
        let dir = root();
        let store = LinuxStationControlSecretStore::open(&dir, unsafe { libc::geteuid() }).unwrap();
        assert!(store
            .provision("bad", context(), [0; 32], vec![0x5a; 32])
            .is_err());
        assert!(!dir.join("credential-bad.json").exists());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

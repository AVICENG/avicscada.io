//! Durable local user/session repository.
//!
//! This store persists only password PHC verifiers and one-way session/CSRF
//! token digests. Bearer tokens are never accepted by persistence methods
//! except transiently for lookup/touch/revoke and are never written to disk.
//! The file lock serializes all operations across processes on a local
//! filesystem. Network-filesystem semantics are not claimed.

use crate::{
    hash_session_token, PasswordVerifierString, SecurityError, SessionRecord, SessionValidity,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const STORE_SCHEMA_VERSION: u16 = 1;
const MAX_STORE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_USERS: usize = 100_000;
const MAX_SESSIONS: usize = 1_000_000;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserRecord {
    pub user_id: String,
    /// Canonical lowercase ASCII username used for lookup.
    pub username: String,
    pub password_verifier: PasswordVerifierString,
    pub enabled: bool,
    pub revision: u64,
    pub auth_epoch: u64,
    pub failed_login_count: u32,
    pub locked_until_unix: Option<u64>,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
}

impl UserRecord {
    pub fn new(
        user_id: impl Into<String>,
        username: &str,
        password_verifier: PasswordVerifierString,
        now_unix: u64,
    ) -> Result<Self, SecurityStoreError> {
        let user_id = user_id.into();
        validate_user_id(&user_id)?;
        let username = normalize_username(username)?;
        if !password_verifier.as_phc().starts_with("$argon2id$") {
            return Err(SecurityStoreError::InvalidUserRecord);
        }
        Ok(Self {
            user_id,
            username,
            password_verifier,
            enabled: true,
            revision: 1,
            auth_epoch: 1,
            failed_login_count: 0,
            locked_until_unix: None,
            created_at_unix: now_unix,
            updated_at_unix: now_unix,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecurityStoreError {
    Io,
    CorruptStore,
    UnsupportedSchema,
    StoreTooLarge,
    CapacityExceeded,
    InvalidUserId,
    InvalidUsername,
    InvalidUserRecord,
    DuplicateUserId,
    DuplicateUsername,
    UserNotFound,
    RevisionConflict,
    InvalidSession,
    SessionNotFound,
    InvalidToken,
    Security(SecurityError),
}

impl From<SecurityError> for SecurityStoreError {
    fn from(value: SecurityError) -> Self {
        Self::Security(value)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecurityDatabase {
    schema_version: u16,
    users: BTreeMap<String, UserRecord>,
    /// Keyed by lowercase hex SHA-256 digest of the opaque session token.
    sessions: BTreeMap<String, SessionRecord>,
}

impl Default for SecurityDatabase {
    fn default() -> Self {
        Self {
            schema_version: STORE_SCHEMA_VERSION,
            users: BTreeMap::new(),
            sessions: BTreeMap::new(),
        }
    }
}

struct StoreLock(File);

impl StoreLock {
    fn acquire(root: &Path) -> Result<Self, SecurityStoreError> {
        fs::create_dir_all(root).map_err(|_| SecurityStoreError::Io)?;
        set_private_directory(root)?;
        let lock_path = root.join(".avic-security-store.lock");
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(lock_path)
            .map_err(|_| SecurityStoreError::Io)?;
        set_private_file(&file)?;
        file.lock_exclusive().map_err(|_| SecurityStoreError::Io)?;
        Ok(Self(file))
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

#[derive(Clone, Debug)]
pub struct UserSessionStore {
    root: PathBuf,
}

impl UserSessionStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, SecurityStoreError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(|_| SecurityStoreError::Io)?;
        set_private_directory(&root)?;
        let metadata = fs::metadata(&root).map_err(|_| SecurityStoreError::Io)?;
        if !metadata.is_dir() {
            return Err(SecurityStoreError::Io);
        }
        Ok(Self { root })
    }

    fn database_path(&self) -> PathBuf {
        self.root.join("security-store.json")
    }

    fn with_database<T>(
        &self,
        write: bool,
        operation: impl FnOnce(&mut SecurityDatabase) -> Result<T, SecurityStoreError>,
    ) -> Result<T, SecurityStoreError> {
        let _lock = StoreLock::acquire(&self.root)?;
        let path = self.database_path();
        let mut database = if path.exists() {
            let metadata = fs::metadata(&path).map_err(|_| SecurityStoreError::Io)?;
            if metadata.len() > MAX_STORE_BYTES {
                return Err(SecurityStoreError::StoreTooLarge);
            }
            let mut file = File::open(&path).map_err(|_| SecurityStoreError::Io)?;
            set_private_file(&file)?;
            let mut bytes = Vec::with_capacity(metadata.len() as usize);
            file.read_to_end(&mut bytes)
                .map_err(|_| SecurityStoreError::Io)?;
            let decoded: SecurityDatabase =
                serde_json::from_slice(&bytes).map_err(|_| SecurityStoreError::CorruptStore)?;
            if decoded.schema_version != STORE_SCHEMA_VERSION {
                return Err(SecurityStoreError::UnsupportedSchema);
            }
            validate_database(&decoded)?;
            decoded
        } else {
            SecurityDatabase::default()
        };

        let result = operation(&mut database)?;
        if write {
            let bytes =
                serde_json::to_vec(&database).map_err(|_| SecurityStoreError::CorruptStore)?;
            if bytes.len() as u64 > MAX_STORE_BYTES {
                return Err(SecurityStoreError::StoreTooLarge);
            }
            atomic_replace(&path, &bytes)?;
        }
        Ok(result)
    }

    pub fn create_user(&self, user: UserRecord) -> Result<(), SecurityStoreError> {
        validate_user(&user)?;
        self.with_database(true, |database| {
            if database.users.contains_key(&user.user_id) {
                return Err(SecurityStoreError::DuplicateUserId);
            }
            if database
                .users
                .values()
                .any(|existing| existing.username == user.username)
            {
                return Err(SecurityStoreError::DuplicateUsername);
            }
            if database.users.len() >= MAX_USERS {
                return Err(SecurityStoreError::CapacityExceeded);
            }
            database.users.insert(user.user_id.clone(), user);
            Ok(())
        })
    }

    pub fn user_by_id(&self, user_id: &str) -> Result<UserRecord, SecurityStoreError> {
        self.with_database(false, |database| {
            database
                .users
                .get(user_id)
                .cloned()
                .ok_or(SecurityStoreError::UserNotFound)
        })
    }

    pub fn user_by_username(&self, username: &str) -> Result<UserRecord, SecurityStoreError> {
        let username = normalize_username(username)?;
        self.with_database(false, |database| {
            database
                .users
                .values()
                .find(|user| user.username == username)
                .cloned()
                .ok_or(SecurityStoreError::UserNotFound)
        })
    }

    /// Optimistic update. Immutable identity/creation fields cannot be changed.
    pub fn replace_user(
        &self,
        proposed: UserRecord,
        expected_revision: u64,
    ) -> Result<UserRecord, SecurityStoreError> {
        validate_user(&proposed)?;
        self.with_database(true, |database| {
            let current = database
                .users
                .get(&proposed.user_id)
                .ok_or(SecurityStoreError::UserNotFound)?;
            if current.revision != expected_revision
                || proposed.revision != expected_revision.saturating_add(1)
                || current.username != proposed.username
                || current.created_at_unix != proposed.created_at_unix
                || proposed.auth_epoch < current.auth_epoch
                || proposed.updated_at_unix < current.updated_at_unix
                || ((current.password_verifier != proposed.password_verifier
                    || current.enabled != proposed.enabled)
                    && proposed.auth_epoch <= current.auth_epoch)
            {
                return Err(SecurityStoreError::RevisionConflict);
            }
            if database
                .users
                .values()
                .any(|user| user.user_id != proposed.user_id && user.username == proposed.username)
            {
                return Err(SecurityStoreError::DuplicateUsername);
            }
            database
                .users
                .insert(proposed.user_id.clone(), proposed.clone());
            Ok(proposed)
        })
    }

    /// Atomically records a failed credential check and applies account lockout.
    /// The caller must perform a password hash verification before invoking this.
    pub fn record_failed_login(
        &self,
        user_id: &str,
        expected_auth_epoch: u64,
        now_unix: u64,
        max_attempts: u32,
        lockout_seconds: u64,
    ) -> Result<UserRecord, SecurityStoreError> {
        if max_attempts == 0 || lockout_seconds == 0 {
            return Err(SecurityStoreError::InvalidUserRecord);
        }
        self.with_database(true, |database| {
            let user = database
                .users
                .get_mut(user_id)
                .ok_or(SecurityStoreError::UserNotFound)?;
            if user.auth_epoch != expected_auth_epoch {
                return Err(SecurityStoreError::RevisionConflict);
            }
            if now_unix < user.updated_at_unix {
                return Err(SecurityStoreError::InvalidUserRecord);
            }
            if user.locked_until_unix.is_some_and(|until| until > now_unix) {
                return Ok(user.clone());
            }
            if user.locked_until_unix.is_some() {
                user.failed_login_count = 0;
                user.locked_until_unix = None;
            }
            user.failed_login_count = user.failed_login_count.saturating_add(1);
            if user.failed_login_count >= max_attempts {
                user.locked_until_unix = Some(now_unix.saturating_add(lockout_seconds));
            }
            user.revision = user
                .revision
                .checked_add(1)
                .ok_or(SecurityStoreError::InvalidUserRecord)?;
            user.updated_at_unix = now_unix;
            Ok(user.clone())
        })
    }

    /// Clears account lockout state after a successful credential verification.
    pub fn clear_failed_login_state(
        &self,
        user_id: &str,
        expected_auth_epoch: u64,
        expected_verifier: &PasswordVerifierString,
        now_unix: u64,
    ) -> Result<UserRecord, SecurityStoreError> {
        self.with_database(true, |database| {
            let user = database
                .users
                .get_mut(user_id)
                .ok_or(SecurityStoreError::UserNotFound)?;
            if user.auth_epoch != expected_auth_epoch
                || &user.password_verifier != expected_verifier
            {
                return Err(SecurityStoreError::RevisionConflict);
            }
            if now_unix < user.updated_at_unix {
                return Err(SecurityStoreError::InvalidUserRecord);
            }
            if user.failed_login_count != 0 || user.locked_until_unix.is_some() {
                user.failed_login_count = 0;
                user.locked_until_unix = None;
                user.revision = user
                    .revision
                    .checked_add(1)
                    .ok_or(SecurityStoreError::InvalidUserRecord)?;
                user.updated_at_unix = now_unix;
            }
            Ok(user.clone())
        })
    }

    pub fn create_session(&self, session: SessionRecord) -> Result<(), SecurityStoreError> {
        validate_session(&session)?;
        let key = session.session_token_hash.to_hex();
        self.with_database(true, |database| {
            let user = database
                .users
                .get(&session.user_id)
                .ok_or(SecurityStoreError::UserNotFound)?;
            if !user.enabled
                || session.user_auth_epoch != user.auth_epoch
                || session.revoked_at_unix.is_some()
            {
                return Err(SecurityStoreError::InvalidSession);
            }
            if database.sessions.contains_key(&key)
                || database
                    .sessions
                    .values()
                    .any(|existing| existing.session_id == session.session_id)
            {
                return Err(SecurityStoreError::InvalidSession);
            }
            if database.sessions.len() >= MAX_SESSIONS {
                return Err(SecurityStoreError::CapacityExceeded);
            }
            database.sessions.insert(key, session);
            Ok(())
        })
    }

    pub fn session_by_token(
        &self,
        token: &str,
        now_unix: u64,
    ) -> Result<SessionRecord, SecurityStoreError> {
        let hash = hash_session_token(token).map_err(|_| SecurityStoreError::InvalidToken)?;
        let key = hash.to_hex();
        self.with_database(false, |database| {
            let session = database
                .sessions
                .get(&key)
                .cloned()
                .ok_or(SecurityStoreError::SessionNotFound)?;
            let user = database
                .users
                .get(&session.user_id)
                .ok_or(SecurityStoreError::SessionNotFound)?;
            if !user.enabled || session.user_auth_epoch != user.auth_epoch {
                return Err(SecurityStoreError::SessionNotFound);
            }
            match session.validity_at(now_unix)? {
                SessionValidity::Active => Ok(session),
                _ => Err(SecurityStoreError::SessionNotFound),
            }
        })
    }

    /// Touches an active session under the same cross-process lock used for
    /// revocation, so a revoked session cannot be resurrected by a stale reader.
    pub fn touch_session(
        &self,
        token: &str,
        now_unix: u64,
    ) -> Result<SessionRecord, SecurityStoreError> {
        let hash = hash_session_token(token).map_err(|_| SecurityStoreError::InvalidToken)?;
        let key = hash.to_hex();
        self.with_database(true, |database| {
            let (user_id, session_epoch) = database
                .sessions
                .get(&key)
                .map(|session| (session.user_id.clone(), session.user_auth_epoch))
                .ok_or(SecurityStoreError::SessionNotFound)?;
            let user = database
                .users
                .get(&user_id)
                .ok_or(SecurityStoreError::SessionNotFound)?;
            if !user.enabled || session_epoch != user.auth_epoch {
                return Err(SecurityStoreError::SessionNotFound);
            }
            let session = database
                .sessions
                .get_mut(&key)
                .ok_or(SecurityStoreError::SessionNotFound)?;
            if session.validity_at(now_unix)? != SessionValidity::Active {
                return Err(SecurityStoreError::SessionNotFound);
            }
            session.last_seen_at_unix = now_unix;
            Ok(session.clone())
        })
    }

    pub fn revoke_session(&self, token: &str, now_unix: u64) -> Result<(), SecurityStoreError> {
        let hash = hash_session_token(token).map_err(|_| SecurityStoreError::InvalidToken)?;
        let key = hash.to_hex();
        self.with_database(true, |database| {
            let session = database
                .sessions
                .get_mut(&key)
                .ok_or(SecurityStoreError::SessionNotFound)?;
            if now_unix < session.created_at_unix {
                return Err(SecurityStoreError::InvalidSession);
            }
            if session.revoked_at_unix.is_none() {
                session.revoked_at_unix = Some(now_unix);
            }
            Ok(())
        })
    }

    pub fn revoke_all_user_sessions(
        &self,
        user_id: &str,
        now_unix: u64,
    ) -> Result<usize, SecurityStoreError> {
        self.with_database(true, |database| {
            if !database.users.contains_key(user_id) {
                return Err(SecurityStoreError::UserNotFound);
            }
            let mut revoked = 0;
            for session in database.sessions.values_mut() {
                if session.user_id == user_id && session.revoked_at_unix.is_none() {
                    if now_unix < session.created_at_unix {
                        return Err(SecurityStoreError::InvalidSession);
                    }
                    session.revoked_at_unix = Some(now_unix);
                    revoked += 1;
                }
            }
            Ok(revoked)
        })
    }

    pub fn purge_inactive_sessions(&self, now_unix: u64) -> Result<usize, SecurityStoreError> {
        self.with_database(true, |database| {
            let before = database.sessions.len();
            database.sessions.retain(|_, session| {
                matches!(session.validity_at(now_unix), Ok(SessionValidity::Active))
            });
            Ok(before - database.sessions.len())
        })
    }
}

fn validate_user_id(value: &str) -> Result<(), SecurityStoreError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(SecurityStoreError::InvalidUserId);
    }
    Ok(())
}

fn normalize_username(value: &str) -> Result<String, SecurityStoreError> {
    let normalized = value.trim().to_ascii_lowercase();
    if !(3..=64).contains(&normalized.len())
        || !normalized.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'.' | b'_' | b'-' | b'@')
        })
    {
        return Err(SecurityStoreError::InvalidUsername);
    }
    Ok(normalized)
}

fn validate_user(user: &UserRecord) -> Result<(), SecurityStoreError> {
    validate_user_id(&user.user_id)?;
    if normalize_username(&user.username)? != user.username
        || PasswordVerifierString::from_phc(user.password_verifier.as_phc().to_owned()).is_err()
        || user.revision == 0
        || user.auth_epoch == 0
        || user.updated_at_unix < user.created_at_unix
    {
        return Err(SecurityStoreError::InvalidUserRecord);
    }
    Ok(())
}

fn validate_session(session: &SessionRecord) -> Result<(), SecurityStoreError> {
    if session.session_id.trim().is_empty()
        || session.session_id.len() > 128
        || session.user_id.trim().is_empty()
        || session.idle_timeout_seconds == 0
        || session.absolute_expires_at_unix <= session.created_at_unix
        || session.last_seen_at_unix < session.created_at_unix
        || session.user_auth_epoch == 0
        || session
            .revoked_at_unix
            .is_some_and(|revoked| revoked < session.created_at_unix)
    {
        return Err(SecurityStoreError::InvalidSession);
    }
    Ok(())
}

fn validate_database(database: &SecurityDatabase) -> Result<(), SecurityStoreError> {
    if database.users.len() > MAX_USERS || database.sessions.len() > MAX_SESSIONS {
        return Err(SecurityStoreError::CapacityExceeded);
    }
    for (key, user) in &database.users {
        validate_user(user)?;
        if key != &user.user_id {
            return Err(SecurityStoreError::CorruptStore);
        }
    }
    let mut session_ids = BTreeSet::new();
    for (key, session) in &database.sessions {
        validate_session(session)?;
        if !session_ids.insert(session.session_id.as_str()) {
            return Err(SecurityStoreError::CorruptStore);
        }
        if key != &session.session_token_hash.to_hex()
            || !database.users.contains_key(&session.user_id)
        {
            return Err(SecurityStoreError::CorruptStore);
        }
    }
    Ok(())
}

fn set_private_directory(_path: &Path) -> Result<(), SecurityStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(_path, fs::Permissions::from_mode(0o700))
            .map_err(|_| SecurityStoreError::Io)?;
    }
    Ok(())
}

fn set_private_file(_file: &File) -> Result<(), SecurityStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = _file
            .metadata()
            .map_err(|_| SecurityStoreError::Io)?
            .permissions();
        permissions.set_mode(0o600);
        _file
            .set_permissions(permissions)
            .map_err(|_| SecurityStoreError::Io)?;
    }
    Ok(())
}

fn atomic_replace(target: &Path, bytes: &[u8]) -> Result<(), SecurityStoreError> {
    let parent = target.parent().ok_or(SecurityStoreError::Io)?;
    let file_name = target
        .file_name()
        .ok_or(SecurityStoreError::Io)?
        .to_string_lossy();
    let mut temp_path = None;
    let mut temp_file = None;
    for _ in 0..32 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".{file_name}.{}.{}.tmp",
            std::process::id(),
            sequence
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                temp_path = Some(candidate);
                temp_file = Some(file);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(SecurityStoreError::Io),
        }
    }
    let temp_path = temp_path.ok_or(SecurityStoreError::Io)?;
    let result = (|| {
        let mut file = temp_file.ok_or(SecurityStoreError::Io)?;
        file.write_all(bytes).map_err(|_| SecurityStoreError::Io)?;
        file.sync_all().map_err(|_| SecurityStoreError::Io)?;
        drop(file);
        replace_file(&temp_path, target)?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

#[cfg(unix)]
fn replace_file(source: &Path, target: &Path) -> Result<(), SecurityStoreError> {
    fs::rename(source, target).map_err(|_| SecurityStoreError::Io)
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> Result<(), SecurityStoreError> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let source_w: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let target_w: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe {
        MoveFileExW(
            source_w.as_ptr(),
            target_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(SecurityStoreError::Io)
    } else {
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
fn replace_file(_source: &Path, _target: &Path) -> Result<(), SecurityStoreError> {
    Err(SecurityStoreError::Io)
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), SecurityStoreError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| SecurityStoreError::Io)
}

#[cfg(windows)]
fn sync_directory(_path: &Path) -> Result<(), SecurityStoreError> {
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn sync_directory(_path: &Path) -> Result<(), SecurityStoreError> {
    Err(SecurityStoreError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hash_password, issue_session_tokens};
    use std::{
        sync::{Arc, Barrier},
        thread,
    };
    use tempfile::tempdir;

    fn user() -> UserRecord {
        UserRecord::new(
            "user-01",
            "Engineer@AVIC",
            hash_password("correct horse battery staple").unwrap(),
            100,
        )
        .unwrap()
    }

    fn session(user_id: &str) -> (SessionRecord, String) {
        let tokens = issue_session_tokens().unwrap();
        let record = SessionRecord {
            session_id: "session-01".into(),
            user_id: user_id.into(),
            user_auth_epoch: 1,
            session_token_hash: tokens.session.session_lookup_hash().unwrap(),
            csrf_token_hash: tokens.csrf.csrf_storage_hash().unwrap(),
            created_at_unix: 100,
            last_seen_at_unix: 100,
            absolute_expires_at_unix: 10_000,
            idle_timeout_seconds: 300,
            revoked_at_unix: None,
        };
        (record, tokens.session.expose().to_owned())
    }

    #[test]
    fn user_and_password_verifier_survive_reopen_without_plaintext_password() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        let record = user();
        store.create_user(record.clone()).unwrap();
        drop(store);
        let reopened = UserSessionStore::open(root.path()).unwrap();
        let loaded = reopened.user_by_username("ENGINEER@AVIC").unwrap();
        assert_eq!(loaded, record);
        let bytes = fs::read(reopened.database_path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("correct horse battery staple"));
        assert!(String::from_utf8_lossy(&bytes).contains("$argon2id$"));
    }

    #[test]
    fn duplicate_username_is_case_insensitive_and_rejected() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        let duplicate = UserRecord::new(
            "user-02",
            "engineer@avic",
            hash_password("another correct horse battery staple").unwrap(),
            100,
        )
        .unwrap();
        assert_eq!(
            store.create_user(duplicate),
            Err(SecurityStoreError::DuplicateUsername)
        );
    }

    #[test]
    fn user_updates_use_revision_compare_and_swap() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        let mut next = store.user_by_id("user-01").unwrap();
        next.revision = 2;
        next.failed_login_count = 1;
        next.updated_at_unix = 101;
        store.replace_user(next.clone(), 1).unwrap();
        assert_eq!(
            store.replace_user(next, 1),
            Err(SecurityStoreError::RevisionConflict)
        );
    }

    #[test]
    fn sessions_persist_only_hashes_and_reopen_for_lookup() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        let (record, token) = session("user-01");
        store.create_session(record.clone()).unwrap();
        drop(store);
        let reopened = UserSessionStore::open(root.path()).unwrap();
        assert_eq!(reopened.session_by_token(&token, 101).unwrap(), record);
        let bytes = fs::read(reopened.database_path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains(&token));
    }

    #[test]
    fn changing_password_or_account_state_requires_auth_epoch_advance() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        let (record, token) = session("user-01");
        store.create_session(record).unwrap();

        let mut changed = store.user_by_id("user-01").unwrap();
        changed.revision = 2;
        changed.password_verifier = hash_password("a different secure password").unwrap();
        changed.updated_at_unix = 101;
        assert_eq!(
            store.replace_user(changed.clone(), 1),
            Err(SecurityStoreError::RevisionConflict)
        );

        changed.auth_epoch = 2;
        store.replace_user(changed, 1).unwrap();
        assert_eq!(
            store.session_by_token(&token, 102),
            Err(SecurityStoreError::SessionNotFound)
        );
    }

    #[test]
    fn revoked_session_cannot_be_touched_or_reused() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        let (_record, token) = session("user-01");
        store.create_session(_record).unwrap();
        store.revoke_session(&token, 200).unwrap();
        assert_eq!(
            store.session_by_token(&token, 201),
            Err(SecurityStoreError::SessionNotFound)
        );
        assert_eq!(
            store.touch_session(&token, 201),
            Err(SecurityStoreError::SessionNotFound)
        );
    }

    #[test]
    fn logout_revokes_all_sessions_for_a_user() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        let (first, first_token) = session("user-01");
        store.create_session(first).unwrap();
        let (second, second_token) = session("user-01");
        let mut second = second;
        second.session_id = "session-02".into();
        store.create_session(second).unwrap();
        assert_eq!(store.revoke_all_user_sessions("user-01", 200).unwrap(), 2);
        assert_eq!(
            store.session_by_token(&first_token, 201),
            Err(SecurityStoreError::SessionNotFound)
        );
        assert_eq!(
            store.session_by_token(&second_token, 201),
            Err(SecurityStoreError::SessionNotFound)
        );
    }

    #[test]
    fn concurrent_user_creation_has_one_atomic_winner() {
        let root = tempdir().unwrap();
        let store_a = UserSessionStore::open(root.path()).unwrap();
        let store_b = UserSessionStore::open(root.path()).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let spawn = |store: UserSessionStore, user: UserRecord, barrier: Arc<Barrier>| {
            thread::spawn(move || {
                barrier.wait();
                store.create_user(user)
            })
        };
        let a = spawn(store_a, user(), barrier.clone());
        let duplicate = UserRecord::new(
            "user-02",
            "engineer@avic",
            hash_password("another correct horse battery staple").unwrap(),
            100,
        )
        .unwrap();
        let b = spawn(store_b, duplicate, barrier);
        let outcomes = [a.join().unwrap(), b.join().unwrap()];
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|result| matches!(result, Err(SecurityStoreError::DuplicateUsername)))
                .count(),
            1
        );
    }
}

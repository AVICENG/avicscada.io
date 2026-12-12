//! Durable Rust identity and scoped role-assignment store.
//!
//! Passwords are stored only as validated Argon2id PHC hashes. Role assignments
//! are authoritative server-side records; callers must never populate them
//! from browser claims. This module owns durable session tokens and revocation;
//! login throttling and the HTTP login flow remain separate integration work.

use crate::{
    identity::{hash_password, PasswordHashRecord},
    rbac::{role_permissions, Scope},
    secret_store::{EncryptedSecret, SecretKeyProvider, SecretStore, SecretStoreError},
};
use fs2::FileExt;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, Arc},
};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
const DATABASE_SCHEMA_VERSION: u16 = 1;
const ENCRYPTED_DATABASE_MAGIC: &[u8; 8] = b"AVICIDB1";
const IDENTITY_DATABASE_CONTEXT_PREFIX: &str = "avic/identity-store/v1/";
const MAX_DATABASE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ENCRYPTED_DATABASE_BYTES: u64 = 80 * 1024 * 1024;
const MAX_USERS: usize = 100_000;
const MAX_ROLE_ASSIGNMENTS: usize = 500_000;
const MAX_SESSIONS: usize = 500_000;
const MAX_IDENTIFIER_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleAssignmentScope {
    Installation,
    Project,
    Station,
}

/// Scope is explicit: a Station assignment is always bound to its Project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleAssignment {
    pub assignment_id: String,
    pub user_id: String,
    pub role_id: String,
    pub scope: RoleAssignmentScope,
    pub installation_id: Option<String>,
    pub project_id: Option<String>,
    pub station_id: Option<String>,
    pub assigned_by: String,
    pub assigned_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UserSummary {
    pub user_id: String,
    pub username: String,
    pub display_name: String,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuedSession {
    /// Opaque bearer token; returned only at issuance and never persisted.
    pub token: String,
    pub session_id: String,
    pub user_id: String,
    pub created_at_unix: u64,
    pub idle_expires_at_unix: u64,
    pub absolute_expires_at_unix: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionRecord {
    session_id: String,
    user_id: String,
    token_sha256: String,
    created_at_unix: u64,
    last_seen_at_unix: u64,
    idle_expires_at_unix: u64,
    absolute_expires_at_unix: u64,
    revoked_at_unix: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UserRecord {
    user_id: String,
    username: String,
    username_key: String,
    display_name: String,
    password_hash: String,
    enabled: bool,
    created_at: String,
    updated_at: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityDatabase {
    schema_version: u16,
    revision: u64,
    users: BTreeMap<String, UserRecord>,
    role_assignments: BTreeMap<String, RoleAssignment>,
    #[serde(default)]
    sessions: BTreeMap<String, SessionRecord>,
}

impl Default for IdentityDatabase {
    fn default() -> Self {
        Self {
            schema_version: DATABASE_SCHEMA_VERSION,
            revision: 0,
            users: BTreeMap::new(),
            role_assignments: BTreeMap::new(),
            sessions: BTreeMap::new(),
        }
    }
}

#[derive(Debug)]
pub enum IdentityStoreError {
    Io(std::io::Error),
    Json(serde_json::Error),
    UnsupportedSchema(u16),
    Corrupt(&'static str),
    InvalidField(&'static str),
    UserAlreadyExists,
    UserNotFound,
    AssignmentAlreadyExists,
    AssignmentNotFound,
    UnknownRole,
    UserDisabled,
    RevisionExhausted,
    PasswordHash,
    RandomnessUnavailable,
    Encryption(SecretStoreError),
}

impl fmt::Display for IdentityStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "identity store I/O error: {error}"),
            Self::Json(error) => write!(formatter, "identity store JSON error: {error}"),
            Self::UnsupportedSchema(version) => {
                write!(formatter, "unsupported identity database schema: {version}")
            }
            Self::Corrupt(reason) => write!(formatter, "identity database integrity failure: {reason}"),
            Self::InvalidField(field) => write!(formatter, "invalid identity field: {field}"),
            Self::UserAlreadyExists => formatter.write_str("user already exists"),
            Self::UserNotFound => formatter.write_str("user not found"),
            Self::AssignmentAlreadyExists => formatter.write_str("role assignment already exists"),
            Self::AssignmentNotFound => formatter.write_str("role assignment not found"),
            Self::UnknownRole => formatter.write_str("unknown role identifier"),
            Self::UserDisabled => formatter.write_str("user account is disabled"),
            Self::RevisionExhausted => formatter.write_str("identity database revision exhausted"),
            Self::PasswordHash => formatter.write_str("stored password hash is invalid"),
            Self::RandomnessUnavailable => formatter.write_str("operating-system randomness source is unavailable"),
            Self::Encryption(error) => write!(formatter, "identity database encryption failed: {error}"),
        }
    }
}

impl Error for IdentityStoreError {}

impl From<SecretStoreError> for IdentityStoreError {
    fn from(error: SecretStoreError) -> Self {
        Self::Encryption(error)
    }
}

impl From<std::io::Error> for IdentityStoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for IdentityStoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

struct StoreLock(File);

impl StoreLock {
    fn acquire(path: &Path) -> Result<Self, IdentityStoreError> {
        let lock_path = sibling_path(path, ".lock")?;
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(0x20000); // O_NOFOLLOW: reject lock-file symlinks.
        }
        let file = options.open(lock_path)?;
        verify_private_file_permissions(&file.metadata()?)?;
        file.lock_exclusive()?;
        Ok(Self(file))
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedPermissionGrant {
    pub permission_id: String,
    pub scope: RoleAssignmentScope,
    pub installation_id: Option<String>,
    pub project_id: Option<String>,
    pub station_id: Option<String>,
}

/// Effective authorization that preserves the scope of every role permission.
/// Unlike the legacy Principal permission set, this cannot promote a Station
/// permission to Project scope merely because another assignment covers a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedPrincipal {
    pub user_id: String,
    grants: Vec<ScopedPermissionGrant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedAccessDenied {
    MissingPermission,
    ScopeDenied,
}

impl ScopedPrincipal {
    pub fn require(
        &self,
        permission_id: &str,
        scope: Scope,
        installation_id: Option<&str>,
        project_id: Option<&str>,
        station_id: Option<&str>,
    ) -> Result<(), ScopedAccessDenied> {
        if permission_id.trim().is_empty() {
            return Err(ScopedAccessDenied::MissingPermission);
        }
        let allowed = self.grants.iter().any(|grant| {
            let has_permission = grant.permission_id == permission_id || grant.permission_id == "*";
            if !has_permission { return false; }
            let installation_matches = grant.installation_id.as_deref().is_none_or(|id| {
                id == "*" || installation_id == Some(id)
            });
            match scope {
                Scope::Installation => grant.scope == RoleAssignmentScope::Installation
                    && installation_matches && installation_id.is_some(),
                Scope::Project => installation_matches && project_id.is_some()
                    && match grant.scope {
                        RoleAssignmentScope::Installation => true,
                        RoleAssignmentScope::Project => grant.project_id.as_deref()
                            .is_some_and(|id| id == "*" || project_id == Some(id)),
                        RoleAssignmentScope::Station => false,
                    },
                Scope::Station => installation_matches && project_id.is_some() && station_id.is_some()
                    && match grant.scope {
                        RoleAssignmentScope::Installation => true,
                        RoleAssignmentScope::Project => grant.project_id.as_deref()
                            .is_some_and(|id| id == "*" || project_id == Some(id)),
                        RoleAssignmentScope::Station => {
                            grant.project_id.as_deref().is_some_and(|id| id == "*" || project_id == Some(id))
                                && grant.station_id.as_deref().is_some_and(|id| id == "*" || station_id == Some(id))
                        }
                    },
            }
        });
        if allowed { Ok(()) } else { Err(ScopedAccessDenied::ScopeDenied) }
    }
}

struct IdentityStoreCrypto {
    secrets: SecretStore<Arc<dyn SecretKeyProvider>>,
    context: String,
}

impl fmt::Debug for IdentityStoreCrypto {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("IdentityStoreCrypto").field("context", &self.context).finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct IdentityStore {
    path: PathBuf,
    crypto: Option<Arc<IdentityStoreCrypto>>,
}

impl IdentityStore {
    /// Test-only legacy plaintext fixture. Production builds cannot open or create plaintext stores.
    #[cfg(test)]
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, IdentityStoreError> {
        let path = path.into();
        let parent = path.parent().ok_or(IdentityStoreError::InvalidField("path"))?;
        fs::create_dir_all(parent)?;
        let store = Self { path, crypto: None };
        let _lock = StoreLock::acquire(&store.path)?;
        if store.path.exists() {
            store.load_unlocked()?;
        } else {
            store.write_unlocked(&IdentityDatabase::default(), true)?;
        }
        Ok(store)
    }

    /// Explicitly migrate a legacy plaintext database to encrypted storage.
    /// A durable, mode-restricted backup is created first and retained after success.
    /// The source is replaced only after the encrypted envelope has been decrypted,
    /// byte-compared, and validated successfully.
    pub fn migrate_plaintext_to_encrypted(
        path: impl Into<PathBuf>,
        backup_path: impl Into<PathBuf>,
        keys: Arc<dyn SecretKeyProvider>,
        installation_id: &str,
    ) -> Result<(), IdentityStoreError> {
        validate_identifier("installation_id", installation_id)?;
        let path = path.into();
        let backup_path = backup_path.into();
        if path == backup_path {
            return Err(IdentityStoreError::InvalidField("backup_path"));
        }
        let parent = path.parent().ok_or(IdentityStoreError::InvalidField("path"))?;
        let backup_parent = backup_path.parent().ok_or(IdentityStoreError::InvalidField("backup_path"))?;
        if !parent.exists() || !backup_parent.exists()
            || fs::canonicalize(parent)? != fs::canonicalize(backup_parent)?
        {
            return Err(IdentityStoreError::InvalidField("migration_parent"));
        }

        let _lock = StoreLock::acquire(&path)?;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(0x20000);
        }
        let mut source = options.open(&path)?;
        verify_private_file_permissions(&source.metadata()?)?;
        let metadata = source.metadata()?;
        if metadata.len() > MAX_DATABASE_BYTES {
            return Err(IdentityStoreError::Corrupt("legacy database exceeds size limit"));
        }
        let mut plaintext = Zeroizing::new(Vec::with_capacity(metadata.len() as usize));
        source.read_to_end(&mut plaintext)?;
        if plaintext.starts_with(ENCRYPTED_DATABASE_MAGIC) {
            return Err(IdentityStoreError::Corrupt("database is already encrypted"));
        }
        let database: IdentityDatabase = serde_json::from_slice(plaintext.as_slice())?;
        validate_database(&database)?;

        let mut backup_options = OpenOptions::new();
        backup_options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            backup_options.mode(0o600);
        }
        let mut backup = backup_options.open(&backup_path)?;
        backup.write_all(plaintext.as_slice())?;
        backup.sync_all()?;
        drop(backup);

        let mut backup_read_options = OpenOptions::new();
        backup_read_options.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            backup_read_options.custom_flags(0x20000);
        }
        let mut backup_check = backup_read_options.open(&backup_path)?;
        verify_private_file_permissions(&backup_check.metadata()?)?;
        let mut backup_bytes = Zeroizing::new(Vec::new());
        backup_check.read_to_end(&mut backup_bytes)?;
        if backup_bytes.as_slice() != plaintext.as_slice() {
            return Err(IdentityStoreError::Corrupt("migration backup verification mismatch"));
        }
        let backup_database: IdentityDatabase = serde_json::from_slice(backup_bytes.as_slice())?;
        validate_database(&backup_database)?;
        sync_directory(backup_parent)?;

        let context = format!("{IDENTITY_DATABASE_CONTEXT_PREFIX}{installation_id}");
        let key_provider = keys.clone();
        let secret_store = SecretStore::new(keys);
        let envelope = secret_store.seal(&context, plaintext.as_slice())?;
        let serialized = serde_json::to_vec(&envelope)?;
        let mut encrypted = Vec::with_capacity(ENCRYPTED_DATABASE_MAGIC.len() + serialized.len());
        encrypted.extend_from_slice(ENCRYPTED_DATABASE_MAGIC);
        encrypted.extend_from_slice(&serialized);

        let reopened: EncryptedSecret = serde_json::from_slice(&encrypted[ENCRYPTED_DATABASE_MAGIC.len()..])?;
        let decrypted = secret_store.open(&context, &reopened)?;
        if decrypted.as_slice() != plaintext.as_slice() {
            return Err(IdentityStoreError::Corrupt("encrypted migration verification mismatch"));
        }
        let verified: IdentityDatabase = serde_json::from_slice(decrypted.as_slice())?;
        validate_database(&verified)?;

        // Windows may reject replacement while the legacy source or verified backup
        // still has an open handle. The exclusive StoreLock remains held, so
        // closing these read handles does not release the migration lock.
        drop(backup_check);
        drop(source);

        atomic_replace(&path, &encrypted, false)?;

        let encrypted_store = IdentityStore {
            path,
            crypto: Some(Arc::new(IdentityStoreCrypto {
                secrets: SecretStore::new(key_provider),
                context,
            })),
        };
        encrypted_store.load_unlocked()?;
        Ok(())
    }

    /// Open an encrypted IdentityStore. Existing plaintext JSON is rejected;
    /// callers must use the explicit migration workflow rather than silently
    /// accepting or rewriting legacy data.
    pub fn open_encrypted(
        path: impl Into<PathBuf>,
        keys: Arc<dyn SecretKeyProvider>,
        installation_id: &str,
    ) -> Result<Self, IdentityStoreError> {
        validate_identifier("installation_id", installation_id)?;
        let path = path.into();
        let parent = path.parent().ok_or(IdentityStoreError::InvalidField("path"))?;
        fs::create_dir_all(parent)?;
        let context = format!("{IDENTITY_DATABASE_CONTEXT_PREFIX}{installation_id}");
        let store = Self {
            path,
            crypto: Some(Arc::new(IdentityStoreCrypto {
                secrets: SecretStore::new(keys),
                context,
            })),
        };
        let _lock = StoreLock::acquire(&store.path)?;
        if store.path.exists() {
            store.load_unlocked()?;
        } else {
            store.write_unlocked(&IdentityDatabase::default(), true)?;
        }
        Ok(store)
    }

    pub fn revision(&self) -> Result<u64, IdentityStoreError> {
        let _lock = StoreLock::acquire(&self.path)?;
        Ok(self.load_unlocked()?.revision)
    }

    /// Return public account summaries only; password hashes and session
    /// credentials are never included in this projection.
    pub fn list_users(&self) -> Result<Vec<UserSummary>, IdentityStoreError> {
        let _lock = StoreLock::acquire(&self.path)?;
        let database = self.load_unlocked()?;
        Ok(database.users.values().map(summarize).collect())
    }

    pub fn create_user(
        &self,
        user_id: &str,
        username: &str,
        display_name: &str,
        password: &str,
        timestamp: &str,
    ) -> Result<UserSummary, IdentityStoreError> {
        validate_identifier("user_id", user_id)?;
        validate_identifier("username", username)?;
        validate_display_name(display_name)?;
        validate_timestamp(timestamp)?;
        let username_key = normalize_username(username)?;
        // Expensive Argon2 work happens before acquiring the cross-process lock.
        let password_hash = hash_password(password)
            .map_err(|_| IdentityStoreError::InvalidField("password"))?
            .as_encoded()
            .to_owned();

        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        if database.users.contains_key(user_id)
            || database.users.values().any(|user| user.username_key == username_key)
        {
            return Err(IdentityStoreError::UserAlreadyExists);
        }
        if database.users.len() >= MAX_USERS {
            return Err(IdentityStoreError::InvalidField("user_capacity"));
        }
        let record = UserRecord {
            user_id: user_id.to_owned(),
            username: username.to_owned(),
            username_key,
            display_name: display_name.to_owned(),
            password_hash,
            enabled: true,
            created_at: timestamp.to_owned(),
            updated_at: timestamp.to_owned(),
        };
        let summary = summarize(&record);
        database.users.insert(user_id.to_owned(), record);
        self.commit_unlocked(database)?;
        Ok(summary)
    }

    pub fn set_user_enabled(
        &self,
        user_id: &str,
        enabled: bool,
        timestamp: &str,
    ) -> Result<UserSummary, IdentityStoreError> {
        validate_identifier("user_id", user_id)?;
        validate_timestamp(timestamp)?;
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        let summary = {
            let user = database.users.get_mut(user_id).ok_or(IdentityStoreError::UserNotFound)?;
            user.enabled = enabled;
            user.updated_at = timestamp.to_owned();
            summarize(user)
        };
        if !enabled {
            for session in database.sessions.values_mut().filter(|session| session.user_id == user_id && session.revoked_at_unix.is_none()) {
                session.revoked_at_unix = Some(session.last_seen_at_unix);
            }
        }
        self.commit_unlocked(database)?;
        Ok(summary)
    }

    pub fn verify_password(
        &self,
        username: &str,
        password: &str,
    ) -> Result<bool, IdentityStoreError> {
        let username_key = normalize_username(username)?;
        let password_hash = {
            let _lock = StoreLock::acquire(&self.path)?;
            let database = self.load_unlocked()?;
            let user = database
                .users
                .values()
                .find(|user| user.username_key == username_key)
                .ok_or(IdentityStoreError::UserNotFound)?;
            if !user.enabled {
                return Err(IdentityStoreError::UserDisabled);
            }
            user.password_hash.clone()
        };
        let record = PasswordHashRecord::from_encoded(password_hash)
            .map_err(|_| IdentityStoreError::PasswordHash)?;
        Ok(record.verify(password))
    }

    pub(crate) fn assign_role(
        &self,
        assignment: RoleAssignment,
    ) -> Result<(), IdentityStoreError> {
        validate_assignment(&assignment)?;
        if role_permissions(&assignment.role_id).is_empty() {
            return Err(IdentityStoreError::UnknownRole);
        }
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        if !database.users.contains_key(&assignment.user_id) {
            return Err(IdentityStoreError::UserNotFound);
        }
        if database.role_assignments.contains_key(&assignment.assignment_id) {
            return Err(IdentityStoreError::AssignmentAlreadyExists);
        }
        if database.role_assignments.len() >= MAX_ROLE_ASSIGNMENTS {
            return Err(IdentityStoreError::InvalidField("role_assignment_capacity"));
        }
        database.role_assignments.insert(assignment.assignment_id.clone(), assignment);
        self.commit_unlocked(database)
    }

    /// Remove an assignment only if it is still identical to the record that
    /// was authorized. This closes the lookup/revoke race if an ID is reused.
    pub(crate) fn revoke_role_if_matches(
        &self,
        expected: &RoleAssignment,
    ) -> Result<(), IdentityStoreError> {
        validate_identifier("assignment_id", &expected.assignment_id)?;
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        match database.role_assignments.get(&expected.assignment_id) {
            Some(current) if current == expected => {}
            _ => return Err(IdentityStoreError::AssignmentNotFound),
        }
        database.role_assignments.remove(&expected.assignment_id);
        self.commit_unlocked(database)
    }

    /// Build effective permissions exclusively from persisted assignments.
    /// No role IDs, scopes or object ancestry are accepted from the client.
    /// Build effective permissions exclusively from persisted assignments.
    /// Permission IDs remain attached to their assignment scope at all times.
    pub fn principal_for_user(&self, user_id: &str) -> Result<ScopedPrincipal, IdentityStoreError> {
        validate_identifier("user_id", user_id)?;
        let _lock = StoreLock::acquire(&self.path)?;
        let database = self.load_unlocked()?;
        let user = database.users.get(user_id).ok_or(IdentityStoreError::UserNotFound)?;
        if !user.enabled {
            return Err(IdentityStoreError::UserDisabled);
        }

        let mut grants = Vec::new();
        for assignment in database.role_assignments.values().filter(|item| item.user_id == user_id) {
            for permission_id in role_permissions(&assignment.role_id) {
                grants.push(ScopedPermissionGrant {
                    permission_id: (*permission_id).to_owned(),
                    scope: assignment.scope,
                    installation_id: assignment.installation_id.clone(),
                    project_id: assignment.project_id.clone(),
                    station_id: assignment.station_id.clone(),
                });
            }
        }
        Ok(ScopedPrincipal { user_id: user_id.to_owned(), grants })
    }

    /// Issue a high-entropy opaque session token. Only its SHA-256 digest is persisted.
    pub fn create_session(
        &self,
        user_id: &str,
        now_unix: u64,
        idle_ttl_secs: u64,
        absolute_ttl_secs: u64,
    ) -> Result<IssuedSession, IdentityStoreError> {
        validate_identifier("user_id", user_id)?;
        if idle_ttl_secs == 0 || absolute_ttl_secs == 0 || idle_ttl_secs > absolute_ttl_secs {
            return Err(IdentityStoreError::InvalidField("session_ttl"));
        }
        let idle_expires_at_unix = now_unix.checked_add(idle_ttl_secs)
            .ok_or(IdentityStoreError::InvalidField("session_ttl"))?;
        let absolute_expires_at_unix = now_unix.checked_add(absolute_ttl_secs)
            .ok_or(IdentityStoreError::InvalidField("session_ttl"))?;
        let mut token_bytes = Zeroizing::new([0u8; 32]);
        let mut session_bytes = Zeroizing::new([0u8; 16]);
        OsRng.try_fill_bytes(&mut token_bytes[..])
            .map_err(|_| IdentityStoreError::RandomnessUnavailable)?;
        OsRng.try_fill_bytes(&mut session_bytes[..])
            .map_err(|_| IdentityStoreError::RandomnessUnavailable)?;
        let token = hex_encode(&token_bytes[..]);
        let session_id = hex_encode(&session_bytes[..]);
        let token_sha256 = hex_encode(&Sha256::digest(token.as_bytes()));

        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        let user = database.users.get(user_id).ok_or(IdentityStoreError::UserNotFound)?;
        if !user.enabled {
            return Err(IdentityStoreError::UserDisabled);
        }
        database.sessions.retain(|_, session| {
            session.revoked_at_unix.is_none()
                && session.idle_expires_at_unix > now_unix
                && session.absolute_expires_at_unix > now_unix
        });
        if database.sessions.len() >= MAX_SESSIONS {
            return Err(IdentityStoreError::InvalidField("session_capacity"));
        }
        database.sessions.insert(session_id.clone(), SessionRecord {
            session_id: session_id.clone(),
            user_id: user_id.to_owned(),
            token_sha256,
            created_at_unix: now_unix,
            last_seen_at_unix: now_unix,
            idle_expires_at_unix,
            absolute_expires_at_unix,
            revoked_at_unix: None,
        });
        self.commit_unlocked(database)?;
        Ok(IssuedSession {
            token,
            session_id,
            user_id: user_id.to_owned(),
            created_at_unix: now_unix,
            idle_expires_at_unix,
            absolute_expires_at_unix,
        })
    }

    /// Validate a bearer token, sliding the idle timeout but never the absolute expiry.
    pub fn validate_session(
        &self,
        token: &str,
        now_unix: u64,
        idle_ttl_secs: u64,
    ) -> Result<Option<String>, IdentityStoreError> {
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) || idle_ttl_secs == 0 {
            return Ok(None);
        }
        let token_sha256 = hex_encode(&Sha256::digest(token.as_bytes()));
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        let matching_id = database.sessions.iter().find_map(|(id, session)| {
            let equal = session.token_sha256.as_bytes().ct_eq(token_sha256.as_bytes());
            bool::from(equal).then(|| id.clone())
        });
        let Some(session_id) = matching_id else { return Ok(None); };
        let Some(session) = database.sessions.get(&session_id) else {
            return Err(IdentityStoreError::Corrupt("matched session disappeared"));
        };
        if session.revoked_at_unix.is_some()
            || session.idle_expires_at_unix <= now_unix
            || session.absolute_expires_at_unix <= now_unix
        {
            return Ok(None);
        }
        let user_id = session.user_id.clone();
        let absolute_expiry = session.absolute_expires_at_unix;
        let last_seen_at = session.last_seen_at_unix;
        let user = database.users.get(&user_id).ok_or(IdentityStoreError::Corrupt("session user missing"))?;
        if !user.enabled { return Ok(None); }

        // Do not fsync the identity database on every authenticated HTTP request.
        // Refresh at most once per quarter of the idle TTL; expiry is still checked
        // on every request and the absolute deadline is never extended.
        let refresh_interval = (idle_ttl_secs / 4).max(1);
        if now_unix.saturating_sub(last_seen_at) < refresh_interval {
            return Ok(Some(user_id));
        }

        let next_idle = now_unix.checked_add(idle_ttl_secs)
            .ok_or(IdentityStoreError::InvalidField("session_ttl"))?
            .min(absolute_expiry);
        let session = database.sessions.get_mut(&session_id).expect("matched session exists");
        session.last_seen_at_unix = now_unix;
        session.idle_expires_at_unix = next_idle;
        self.commit_unlocked(database)?;
        Ok(Some(user_id))
    }

    pub fn revoke_session(&self, token: &str, now_unix: u64) -> Result<bool, IdentityStoreError> {
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Ok(false);
        }
        let token_sha256 = hex_encode(&Sha256::digest(token.as_bytes()));
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        let matching_id = database.sessions.iter().find_map(|(id, session)| {
            let equal = session.token_sha256.as_bytes().ct_eq(token_sha256.as_bytes());
            bool::from(equal).then(|| id.clone())
        });
        let Some(session_id) = matching_id else { return Ok(false); };
        let session = database.sessions.get_mut(&session_id).expect("matched session exists");
        if session.revoked_at_unix.is_some() { return Ok(false); }
        session.revoked_at_unix = Some(now_unix);
        self.commit_unlocked(database)?;
        Ok(true)
    }

    pub fn revoke_user_sessions(&self, user_id: &str, now_unix: u64) -> Result<usize, IdentityStoreError> {
        validate_identifier("user_id", user_id)?;
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        if !database.users.contains_key(user_id) { return Err(IdentityStoreError::UserNotFound); }
        let mut revoked = 0;
        for session in database.sessions.values_mut().filter(|session| session.user_id == user_id && session.revoked_at_unix.is_none()) {
            session.revoked_at_unix = Some(now_unix);
            revoked += 1;
        }
        if revoked > 0 { self.commit_unlocked(database)?; }
        Ok(revoked)
    }

    pub fn role_assignments_for_user(
        &self,
        user_id: &str,
    ) -> Result<Vec<RoleAssignment>, IdentityStoreError> {
        validate_identifier("user_id", user_id)?;
        let _lock = StoreLock::acquire(&self.path)?;
        let database = self.load_unlocked()?;
        if !database.users.contains_key(user_id) {
            return Err(IdentityStoreError::UserNotFound);
        }
        Ok(database.role_assignments.values()
            .filter(|assignment| assignment.user_id == user_id)
            .cloned()
            .collect())
    }

    /// Resolve role IDs for one trusted resource location. Installation grants
    /// inherit only within the exact Installation; Project grants inherit only
    /// within the exact Project; Station grants apply only to the exact Station.
    /// Callers must derive these IDs from the committed resource model, never
    /// from browser parameters or a client-provided role list.
    pub fn role_ids_for_resource(
        &self,
        user_id: &str,
        installation_id: Option<&str>,
        project_id: &str,
        station_id: Option<&str>,
    ) -> Result<BTreeSet<String>, IdentityStoreError> {
        validate_identifier("user_id", user_id)?;
        validate_identifier("project_id", project_id)?;
        if let Some(value) = installation_id {
            validate_identifier("installation_id", value)?;
        }
        if let Some(value) = station_id {
            validate_identifier("station_id", value)?;
        }

        let _lock = StoreLock::acquire(&self.path)?;
        let database = self.load_unlocked()?;
        let user = database.users.get(user_id).ok_or(IdentityStoreError::UserNotFound)?;
        if !user.enabled {
            return Err(IdentityStoreError::UserDisabled);
        }

        let installation_matches = |assignment: &RoleAssignment| {
            assignment.installation_id.as_deref().is_none_or(|assigned| {
                installation_id == Some(assigned)
            })
        };
        let mut role_ids = BTreeSet::new();
        for assignment in database.role_assignments.values()
            .filter(|assignment| assignment.user_id == user_id)
        {
            let applies = match assignment.scope {
                RoleAssignmentScope::Installation => {
                    installation_id.is_some()
                        && assignment.installation_id.as_deref() == installation_id
                }
                RoleAssignmentScope::Project => {
                    assignment.project_id.as_deref() == Some(project_id)
                        && installation_matches(assignment)
                }
                RoleAssignmentScope::Station => {
                    assignment.project_id.as_deref() == Some(project_id)
                        && station_id.is_some()
                        && assignment.station_id.as_deref() == station_id
                        && installation_matches(assignment)
                }
            };
            if applies {
                role_ids.insert(assignment.role_id.clone());
            }
        }
        Ok(role_ids)
    }

    fn load_unlocked(&self) -> Result<IdentityDatabase, IdentityStoreError> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(0x20000); // O_NOFOLLOW: reject database symlinks.
        }
        let mut file = options.open(&self.path)?;
        let metadata = file.metadata()?;
        verify_private_file_permissions(&metadata)?;
        let maximum_file_size = if self.crypto.is_some() { MAX_ENCRYPTED_DATABASE_BYTES } else { MAX_DATABASE_BYTES };
        if metadata.len() > maximum_file_size {
            return Err(IdentityStoreError::Corrupt("database exceeds size limit"));
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.read_to_end(&mut bytes)?;
        let database_bytes = if let Some(crypto) = &self.crypto {
            if !bytes.starts_with(ENCRYPTED_DATABASE_MAGIC) {
                return Err(IdentityStoreError::Corrupt("plaintext identity database requires explicit migration"));
            }
            let envelope: EncryptedSecret = serde_json::from_slice(&bytes[ENCRYPTED_DATABASE_MAGIC.len()..])?;
            crypto.secrets.open(&crypto.context, &envelope)?
        } else {
            if bytes.starts_with(ENCRYPTED_DATABASE_MAGIC) {
                return Err(IdentityStoreError::Corrupt("encrypted identity database requires open_encrypted"));
            }
            Zeroizing::new(bytes)
        };
        let database: IdentityDatabase = serde_json::from_slice(database_bytes.as_slice())?;
        validate_database(&database)?;
        Ok(database)
    }

    fn commit_unlocked(&self, mut database: IdentityDatabase) -> Result<(), IdentityStoreError> {
        database.revision = database.revision.checked_add(1)
            .ok_or(IdentityStoreError::RevisionExhausted)?;
        validate_database(&database)?;
        self.write_unlocked(&database, false)
    }

    fn write_unlocked(
        &self,
        database: &IdentityDatabase,
        create_new: bool,
    ) -> Result<(), IdentityStoreError> {
        let bytes = Zeroizing::new(serde_json::to_vec(database)?);
        if bytes.len() as u64 > MAX_DATABASE_BYTES {
            return Err(IdentityStoreError::InvalidField("database_capacity"));
        }
        if let Some(crypto) = &self.crypto {
            let envelope = crypto.secrets.seal(&crypto.context, bytes.as_slice())?;
            let serialized = serde_json::to_vec(&envelope)?;
            let mut encrypted = Vec::with_capacity(ENCRYPTED_DATABASE_MAGIC.len() + serialized.len());
            encrypted.extend_from_slice(ENCRYPTED_DATABASE_MAGIC);
            encrypted.extend_from_slice(&serialized);
            atomic_replace(&self.path, &encrypted, create_new)
        } else {
            atomic_replace(&self.path, bytes.as_slice(), create_new)
        }
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn summarize(user: &UserRecord) -> UserSummary {
    UserSummary {
        user_id: user.user_id.clone(),
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        enabled: user.enabled,
        created_at: user.created_at.clone(),
        updated_at: user.updated_at.clone(),
    }
}

fn validate_database(database: &IdentityDatabase) -> Result<(), IdentityStoreError> {
    if database.schema_version != DATABASE_SCHEMA_VERSION {
        return Err(IdentityStoreError::UnsupportedSchema(database.schema_version));
    }
    if database.users.len() > MAX_USERS || database.role_assignments.len() > MAX_ROLE_ASSIGNMENTS || database.sessions.len() > MAX_SESSIONS {
        return Err(IdentityStoreError::Corrupt("record capacity exceeded"));
    }
    let mut usernames = BTreeSet::new();
    for (key, user) in &database.users {
        validate_identifier("user_id", &user.user_id)
            .map_err(|_| IdentityStoreError::Corrupt("invalid user identifier"))?;
        validate_display_name(&user.display_name)
            .map_err(|_| IdentityStoreError::Corrupt("invalid display name"))?;
        validate_timestamp(&user.created_at)
            .map_err(|_| IdentityStoreError::Corrupt("invalid created_at"))?;
        validate_timestamp(&user.updated_at)
            .map_err(|_| IdentityStoreError::Corrupt("invalid updated_at"))?;
        if key != &user.user_id
            || normalize_username(&user.username).ok().as_deref() != Some(&user.username_key)
            || !usernames.insert(user.username_key.clone())
            || PasswordHashRecord::from_encoded(user.password_hash.clone()).is_err()
        {
            return Err(IdentityStoreError::Corrupt("invalid user record"));
        }
    }
    for (key, assignment) in &database.role_assignments {
        validate_assignment(assignment)
            .map_err(|_| IdentityStoreError::Corrupt("invalid role assignment"))?;
        if key != &assignment.assignment_id
            || !database.users.contains_key(&assignment.user_id)
            || role_permissions(&assignment.role_id).is_empty()
        {
            return Err(IdentityStoreError::Corrupt("invalid role assignment reference"));
        }
    }
    for (key, session) in &database.sessions {
        if key != &session.session_id
            || !database.users.contains_key(&session.user_id)
            || session.token_sha256.len() != 64
            || !session.token_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            || session.idle_expires_at_unix > session.absolute_expires_at_unix
            || session.last_seen_at_unix < session.created_at_unix
        {
            return Err(IdentityStoreError::Corrupt("invalid session record"));
        }
    }
    Ok(())
}

fn validate_assignment(assignment: &RoleAssignment) -> Result<(), IdentityStoreError> {
    validate_identifier("assignment_id", &assignment.assignment_id)?;
    validate_identifier("user_id", &assignment.user_id)?;
    validate_identifier("role_id", &assignment.role_id)?;
    validate_identifier("assigned_by", &assignment.assigned_by)?;
    validate_timestamp(&assignment.assigned_at)?;
    let valid = match assignment.scope {
        RoleAssignmentScope::Installation => {
            assignment.installation_id.as_deref().is_some_and(valid_identifier_value)
                && assignment.project_id.is_none()
                && assignment.station_id.is_none()
        }
        RoleAssignmentScope::Project => {
            assignment.installation_id.as_deref().is_none_or(valid_identifier_value)
                && assignment.project_id.as_deref().is_some_and(valid_identifier_value)
                && assignment.station_id.is_none()
        }
        RoleAssignmentScope::Station => {
            assignment.installation_id.as_deref().is_none_or(valid_identifier_value)
                && assignment.project_id.as_deref().is_some_and(valid_identifier_value)
                && assignment.station_id.as_deref().is_some_and(valid_identifier_value)
        }
    };
    if valid { Ok(()) } else { Err(IdentityStoreError::InvalidField("assignment_scope")) }
}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), IdentityStoreError> {
    if valid_identifier_value(value) { Ok(()) } else { Err(IdentityStoreError::InvalidField(field)) }
}

fn valid_identifier_value(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_IDENTIFIER_BYTES
        && !value.bytes().any(|byte| byte.is_ascii_control())
}

fn validate_display_name(value: &str) -> Result<(), IdentityStoreError> {
    if !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(IdentityStoreError::InvalidField("display_name"))
    }
}

fn validate_timestamp(value: &str) -> Result<(), IdentityStoreError> {
    if !value.trim().is_empty() && value.len() <= 64 && !value.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(IdentityStoreError::InvalidField("timestamp"))
    }
}

fn normalize_username(username: &str) -> Result<String, IdentityStoreError> {
    if username.len() < 3
        || username.len() > 128
        || !username.is_ascii()
        || !username.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._@+-".contains(&byte))
    {
        return Err(IdentityStoreError::InvalidField("username"));
    }
    Ok(username.to_ascii_lowercase())
}

fn sibling_path(path: &Path, suffix: &str) -> Result<PathBuf, IdentityStoreError> {
    let name = path.file_name().ok_or(IdentityStoreError::InvalidField("path"))?;
    let mut name = name.to_os_string();
    name.push(suffix);
    Ok(path.with_file_name(name))
}

fn atomic_replace(
    target: &Path,
    bytes: &[u8],
    create_new: bool,
) -> Result<(), IdentityStoreError> {
    let parent = target.parent().ok_or(IdentityStoreError::InvalidField("path"))?;
    let name = target.file_name().ok_or(IdentityStoreError::InvalidField("path"))?.to_string_lossy();
    let mut selected = None;
    for _ in 0..32 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), sequence));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => { selected = Some((candidate, file)); break; }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(IdentityStoreError::Io(error)),
        }
    }
    let (temporary, mut file) = selected.ok_or(IdentityStoreError::Corrupt("temporary allocation failed"))?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if create_new && target.exists() {
            return Err(IdentityStoreError::Corrupt("database appeared during initialization"));
        }
        replace_file(&temporary, target)?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_file(&temporary); }
    result
}

#[cfg(unix)]
fn replace_file(source: &Path, target: &Path) -> Result<(), IdentityStoreError> {
    fs::rename(source, target)?;
    Ok(())
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> Result<(), IdentityStoreError> {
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
        MoveFileExW(source_wide.as_ptr(), target_wide.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
    };
    if result == 0 { Err(IdentityStoreError::Io(std::io::Error::last_os_error())) } else { Ok(()) }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), IdentityStoreError> {
    File::open(path)?.sync_all()?;
    Ok(())
}

#[cfg(all(windows, test))]
fn sync_directory(_path: &Path) -> Result<(), IdentityStoreError> {
    // Test fixtures do not establish production durability semantics.
    Ok(())
}

#[cfg(all(windows, not(test)))]
fn sync_directory(_path: &Path) -> Result<(), IdentityStoreError> {
    // Do not report a durable commit when the Windows directory-flush
    // implementation has not been established and tested.
    Err(IdentityStoreError::Corrupt(
        "identity store is unavailable: native Windows directory durability is not implemented",
    ))
}

#[cfg(unix)]
fn verify_private_file_permissions(metadata: &fs::Metadata) -> Result<(), IdentityStoreError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    if !metadata.is_file() {
        return Err(IdentityStoreError::Corrupt("identity store path is not a regular file"));
    }
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(IdentityStoreError::Corrupt("identity database permissions are too broad"));
    }

    // Compare the opened inode owner with the effective service UID. This
    // avoids trusting a path-level metadata check that can race with replacement.
    extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid has no arguments and returns the process effective UID.
    let effective_uid = unsafe { geteuid() };
    if metadata.uid() != effective_uid {
        return Err(IdentityStoreError::Corrupt("identity store file owner does not match service user"));
    }
    Ok(())
}

// Unit tests may use temporary, test-owned files on non-Unix hosts. This
// exception is compiled only into test binaries and is never present in the
// production library.
#[cfg(all(not(unix), test))]
fn verify_private_file_permissions(metadata: &fs::Metadata) -> Result<(), IdentityStoreError> {
    if !metadata.is_file() {
        return Err(IdentityStoreError::Corrupt("identity store path is not a regular file"));
    }
    Ok(())
}

// Windows production must fail closed until handle-based owner/SID and DACL
// verification is implemented. A permissive success here would make encrypted
// database contents replaceable by an untrusted local principal.
#[cfg(all(not(unix), not(test)))]
fn verify_private_file_permissions(_metadata: &fs::Metadata) -> Result<(), IdentityStoreError> {
    Err(IdentityStoreError::Corrupt(
        "identity store is unavailable: native Windows owner and DACL verification is not implemented",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn assignment(scope: RoleAssignmentScope) -> RoleAssignment {
        RoleAssignment {
            assignment_id: format!("assignment-{scope:?}"),
            user_id: "user-1".into(),
            role_id: "engineer".into(),
            scope,
            installation_id: Some("installation-1".into()),
            project_id: (scope != RoleAssignmentScope::Installation).then(|| "project-1".into()),
            station_id: (scope == RoleAssignmentScope::Station).then(|| "station-1".into()),
            assigned_by: "admin-1".into(),
            assigned_at: "2026-12-11T00:00:00Z".into(),
        }
    }

    fn store() -> (tempfile::TempDir, IdentityStore) {
        let directory = tempdir().unwrap();
        let store = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        (directory, store)
    }

    fn create_user(store: &IdentityStore) {
        store.create_user(
            "user-1", "Engineer.One", "Engineer One",
            "IndustrialAVIC2026", "2026-12-11T00:00:00Z",
        ).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn accepts_private_identity_files_owned_by_the_service_user() {
        let (_directory, store) = store();
        let metadata = fs::metadata(&store.path).unwrap();
        assert!(verify_private_file_permissions(&metadata).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_regular_identity_store_paths() {
        let directory = tempdir().unwrap();
        assert!(IdentityStore::open(directory.path()).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rejects_database_symlink_without_following_it() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let directory = tempdir().unwrap();
        let target = directory.path().join("target.json");
        fs::write(&target, b"{}").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&target, directory.path().join("identity.json")).unwrap();
        assert!(IdentityStore::open(directory.path().join("identity.json")).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rejects_lock_symlink_without_following_it() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let directory = tempdir().unwrap();
        let target = directory.path().join("lock-target");
        File::create(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&target, directory.path().join("identity.json.lock")).unwrap();
        assert!(IdentityStore::open(directory.path().join("identity.json")).is_err());
    }

    #[test]
    fn creates_user_and_verifies_password_without_exposing_hash() {
        let (_directory, store) = store();
        let summary = store.create_user(
            "user-1", "Engineer.One", "Engineer One",
            "IndustrialAVIC2026", "2026-12-11T00:00:00Z",
        ).unwrap();
        assert_eq!(summary.username, "Engineer.One");
        assert!(store.verify_password("engineer.one", "IndustrialAVIC2026").unwrap());
        assert!(!store.verify_password("ENGINEER.ONE", "wrong password").unwrap());
    }

    #[test]
    fn persists_role_assignment_and_builds_project_scoped_principal() {
        let (_directory, store) = store();
        create_user(&store);
        store.assign_role(assignment(RoleAssignmentScope::Project)).unwrap();
        let principal = store.principal_for_user("user-1").unwrap();
        assert!(principal.require("point.read", Scope::Project, Some("installation-1"), Some("project-1"), None).is_ok());
        assert!(principal.require("point.read", Scope::Project, Some("installation-1"), Some("project-2"), None).is_err());
    }

    #[test]
    fn station_role_does_not_grant_another_station_or_project() {
        let (_directory, store) = store();
        create_user(&store);
        store.assign_role(assignment(RoleAssignmentScope::Station)).unwrap();
        let principal = store.principal_for_user("user-1").unwrap();
        assert!(principal.require("point.read", Scope::Station, Some("installation-1"), Some("project-1"), Some("station-1")).is_ok());
        assert!(principal.require("point.read", Scope::Station, Some("installation-1"), Some("project-1"), Some("station-2")).is_err());
        assert!(principal.require("point.read", Scope::Project, Some("installation-1"), Some("project-1"), None).is_err());
    }

    #[test]
    fn resource_role_resolution_preserves_installation_project_and_station_boundaries() {
        let (_directory, store) = store();
        create_user(&store);

        let mut installation_admin = assignment(RoleAssignmentScope::Installation);
        installation_admin.assignment_id = "installation-admin".into();
        installation_admin.role_id = "avic_security_admin".into();
        store.assign_role(installation_admin).unwrap();

        let mut project_viewer = assignment(RoleAssignmentScope::Project);
        project_viewer.assignment_id = "project-viewer".into();
        project_viewer.role_id = "viewer".into();
        store.assign_role(project_viewer).unwrap();

        let mut station_engineer = assignment(RoleAssignmentScope::Station);
        station_engineer.assignment_id = "station-engineer".into();
        station_engineer.role_id = "engineer".into();
        store.assign_role(station_engineer).unwrap();

        let station_one = store.role_ids_for_resource(
            "user-1", Some("installation-1"), "project-1", Some("station-1"),
        ).unwrap();
        assert_eq!(station_one, BTreeSet::from([
            "avic_security_admin".to_owned(),
            "engineer".to_owned(),
            "viewer".to_owned(),
        ]));

        let station_two = store.role_ids_for_resource(
            "user-1", Some("installation-1"), "project-1", Some("station-2"),
        ).unwrap();
        assert_eq!(station_two, BTreeSet::from([
            "avic_security_admin".to_owned(),
            "viewer".to_owned(),
        ]));

        let other_project = store.role_ids_for_resource(
            "user-1", Some("installation-1"), "project-2", Some("station-1"),
        ).unwrap();
        assert_eq!(other_project, BTreeSet::from([
            "avic_security_admin".to_owned(),
        ]));

        let other_installation = store.role_ids_for_resource(
            "user-1", Some("installation-2"), "project-1", Some("station-1"),
        ).unwrap();
        assert!(other_installation.is_empty());
    }

    #[test]
    fn disabled_user_cannot_resolve_resource_roles() {
        let (_directory, store) = store();
        create_user(&store);
        store.set_user_enabled("user-1", false, "2026-12-11T00:01:00Z").unwrap();
        assert!(matches!(
            store.role_ids_for_resource("user-1", Some("installation-1"), "project-1", Some("station-1")),
            Err(IdentityStoreError::UserDisabled)
        ));
    }

    #[test]
    fn station_role_permission_cannot_be_promoted_by_separate_project_assignment() {
        let (_directory, store) = store();
        create_user(&store);
        let mut project_viewer = assignment(RoleAssignmentScope::Project);
        project_viewer.assignment_id = "project-viewer".into();
        project_viewer.role_id = "viewer".into();
        store.assign_role(project_viewer).unwrap();
        let mut station_engineer = assignment(RoleAssignmentScope::Station);
        station_engineer.assignment_id = "station-engineer".into();
        store.assign_role(station_engineer).unwrap();
        let principal = store.principal_for_user("user-1").unwrap();
        // viewer has point.read at Project scope, but logic.edit comes only
        // from the Station engineer assignment and must remain Station-scoped.
        assert!(principal.require("point.read", Scope::Project, Some("installation-1"), Some("project-1"), None).is_ok());
        assert!(principal.require("logic.edit", Scope::Project, Some("installation-1"), Some("project-1"), None).is_err());
        assert!(principal.require("logic.edit", Scope::Station, Some("installation-1"), Some("project-1"), Some("station-1")).is_ok());
    }

    #[test]
    fn session_token_survives_reopen_but_only_digest_is_persisted() {
        let (directory, store) = store();
        create_user(&store);
        let issued = store.create_session("user-1", 1_000, 300, 3_600).unwrap();
        assert_eq!(store.validate_session(&issued.token, 1_100, 300).unwrap().as_deref(), Some("user-1"));
        drop(store);
        let reopened = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        assert_eq!(reopened.validate_session(&issued.token, 1_200, 300).unwrap().as_deref(), Some("user-1"));
        let raw = fs::read_to_string(directory.path().join("identity.json")).unwrap();
        assert!(!raw.contains(&issued.token));
    }

    #[test]
    fn session_validation_throttles_durable_idle_refreshes() {
        let (_directory, store) = store();
        create_user(&store);
        let issued = store.create_session("user-1", 1_000, 300, 3_600).unwrap();
        let issued_revision = store.revision().unwrap();

        // Validation remains successful, but an early request does not rewrite
        // the database or force an fsync.
        assert_eq!(store.validate_session(&issued.token, 1_010, 300).unwrap().as_deref(), Some("user-1"));
        assert_eq!(store.revision().unwrap(), issued_revision);

        // At one quarter of the idle TTL the idle deadline is durably refreshed.
        assert_eq!(store.validate_session(&issued.token, 1_075, 300).unwrap().as_deref(), Some("user-1"));
        assert_eq!(store.revision().unwrap(), issued_revision + 1);

        // The refreshed idle deadline is 1_375 and is enforced exactly.
        assert!(store.validate_session(&issued.token, 1_375, 300).unwrap().is_none());
    }

    #[test]
    fn session_idle_and_absolute_expiry_are_enforced() {
        let (_directory, store) = store();
        create_user(&store);
        let issued = store.create_session("user-1", 1_000, 100, 200).unwrap();
        assert!(store.validate_session(&issued.token, 1_100, 100).unwrap().is_none());
        let second = store.create_session("user-1", 2_000, 100, 200).unwrap();
        assert!(store.validate_session(&second.token, 2_050, 100).unwrap().is_some());
        assert!(store.validate_session(&second.token, 2_201, 100).unwrap().is_none());
    }

    #[test]
    fn session_revoke_and_user_disable_invalidate_existing_tokens() {
        let (_directory, store) = store();
        create_user(&store);
        let first = store.create_session("user-1", 1_000, 300, 3_600).unwrap();
        assert!(store.revoke_session(&first.token, 1_001).unwrap());
        assert!(store.validate_session(&first.token, 1_002, 300).unwrap().is_none());
        let second = store.create_session("user-1", 2_000, 300, 3_600).unwrap();
        store.set_user_enabled("user-1", false, "2026-12-11T00:01:00Z").unwrap();
        assert!(store.validate_session(&second.token, 2_001, 300).unwrap().is_none());
    }

    #[test]
    fn disabled_user_cannot_build_a_principal_or_verify_password() {
        let (_directory, store) = store();
        create_user(&store);
        store.set_user_enabled("user-1", false, "2026-12-11T00:01:00Z").unwrap();
        assert!(matches!(store.principal_for_user("user-1"), Err(IdentityStoreError::UserDisabled)));
        assert!(matches!(store.verify_password("Engineer.One", "IndustrialAVIC2026"), Err(IdentityStoreError::UserDisabled)));
    }

    #[test]
    fn duplicate_usernames_are_case_insensitive_and_unknown_roles_fail_closed() {
        let (_directory, store) = store();
        create_user(&store);
        assert!(matches!(
            store.create_user("user-2", "ENGINEER.ONE", "Second", "IndustrialAVIC2027", "2026-12-11T00:00:00Z"),
            Err(IdentityStoreError::UserAlreadyExists)
        ));
        let mut unknown = assignment(RoleAssignmentScope::Project);
        unknown.role_id = "browser_admin".into();
        assert!(matches!(store.assign_role(unknown), Err(IdentityStoreError::UnknownRole)));
    }

    #[test]
    fn store_reopens_with_accounts_and_role_assignments_intact() {
        let (directory, store) = store();
        create_user(&store);
        store.assign_role(assignment(RoleAssignmentScope::Project)).unwrap();
        drop(store);
        let reopened = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        assert_eq!(reopened.role_assignments_for_user("user-1").unwrap().len(), 1);
        assert!(reopened.verify_password("Engineer.One", "IndustrialAVIC2026").unwrap());
    }


    struct IdentityTestKeys;

    impl SecretKeyProvider for IdentityTestKeys {
        fn active_key(&self) -> Result<crate::secret_store::SecretKey, SecretStoreError> {
            crate::secret_store::SecretKey::new("identity-test-key", [0x5Au8; 32])
        }

        fn key_by_id(&self, key_id: &str) -> Result<crate::secret_store::SecretKey, SecretStoreError> {
            if key_id != "identity-test-key" {
                return Err(SecretStoreError::KeyUnavailable);
            }
            self.active_key()
        }
    }

    fn encrypted_store(path: PathBuf) -> Result<IdentityStore, IdentityStoreError> {
        IdentityStore::open_encrypted(path, Arc::new(IdentityTestKeys), "installation-test")
    }

    #[test]
    fn encrypted_identity_store_persists_ciphertext_and_reopens() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("identity.db");
        let store = encrypted_store(path.clone()).unwrap();
        create_user(&store);
        drop(store);

        let raw = fs::read(&path).unwrap();
        assert!(raw.starts_with(ENCRYPTED_DATABASE_MAGIC));
        assert!(!raw.windows(b"Engineer.One".len()).any(|w| w == b"Engineer.One"));
        assert!(!raw.windows(b"IndustrialAVIC2026".len()).any(|w| w == b"IndustrialAVIC2026"));

        let reopened = encrypted_store(path).unwrap();
        assert!(reopened.verify_password("Engineer.One", "IndustrialAVIC2026").unwrap());
        assert_eq!(reopened.list_users().unwrap().len(), 1);
    }

    #[test]
    fn encrypted_open_rejects_legacy_plaintext_without_modifying_it() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("identity.json");
        let legacy = IdentityStore::open(&path).unwrap();
        create_user(&legacy);
        drop(legacy);
        let before = fs::read(&path).unwrap();

        assert!(matches!(
            encrypted_store(path.clone()),
            Err(IdentityStoreError::Corrupt("plaintext identity database requires explicit migration"))
        ));
        assert_eq!(fs::read(path).unwrap(), before);
    }

    #[test]
    fn encrypted_identity_store_tampering_fails_closed() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("identity.db");
        let store = encrypted_store(path.clone()).unwrap();
        create_user(&store);
        drop(store);

        let mut raw = fs::read(&path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        fs::write(&path, raw).unwrap();
        assert!(encrypted_store(path).is_err());
    }


    #[test]
    fn explicit_migration_keeps_backup_and_replaces_source_with_verified_ciphertext() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("identity.json");
        let backup = directory.path().join("identity.json.pre-encryption.bak");
        let legacy = IdentityStore::open(source.clone()).unwrap();
        create_user(&legacy);
        legacy.assign_role(assignment(RoleAssignmentScope::Project)).unwrap();
        drop(legacy);
        let original = fs::read(&source).unwrap();

        IdentityStore::migrate_plaintext_to_encrypted(
            source.clone(), backup.clone(), Arc::new(IdentityTestKeys), "installation-test",
        ).unwrap();

        assert_eq!(fs::read(&backup).unwrap(), original);
        let encrypted = fs::read(&source).unwrap();
        assert!(encrypted.starts_with(ENCRYPTED_DATABASE_MAGIC));
        assert!(!encrypted.windows(b"Engineer.One".len()).any(|w| w == b"Engineer.One"));
        let reopened = encrypted_store(source).unwrap();
        assert!(reopened.verify_password("Engineer.One", "IndustrialAVIC2026").unwrap());
        assert_eq!(reopened.role_assignments_for_user("user-1").unwrap().len(), 1);
    }

    #[test]
    fn migration_refuses_existing_backup_and_leaves_plaintext_source_unchanged() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("identity.json");
        let backup = directory.path().join("identity.backup");
        let legacy = IdentityStore::open(source.clone()).unwrap();
        create_user(&legacy);
        drop(legacy);
        let original = fs::read(&source).unwrap();
        fs::write(&backup, b"do-not-overwrite").unwrap();

        assert!(IdentityStore::migrate_plaintext_to_encrypted(
            source.clone(), backup.clone(), Arc::new(IdentityTestKeys), "installation-test",
        ).is_err());
        assert_eq!(fs::read(&source).unwrap(), original);
        assert_eq!(fs::read(&backup).unwrap(), b"do-not-overwrite");
    }

    struct MissingIdentityTestKeys;

    impl SecretKeyProvider for MissingIdentityTestKeys {
        fn active_key(&self) -> Result<crate::secret_store::SecretKey, SecretStoreError> {
            Err(SecretStoreError::KeyUnavailable)
        }

        fn key_by_id(&self, _key_id: &str) -> Result<crate::secret_store::SecretKey, SecretStoreError> {
            Err(SecretStoreError::KeyUnavailable)
        }
    }

    #[test]
    fn migration_key_failure_preserves_source_and_verified_backup() {
        let directory = tempdir().unwrap();
        let source = directory.path().join("identity.json");
        let backup = directory.path().join("identity.json.pre-encryption.bak");
        let legacy = IdentityStore::open(source.clone()).unwrap();
        create_user(&legacy);
        drop(legacy);
        let original = fs::read(&source).unwrap();

        assert!(IdentityStore::migrate_plaintext_to_encrypted(
            source.clone(),
            backup.clone(),
            Arc::new(MissingIdentityTestKeys),
            "installation-test",
        ).is_err());

        assert_eq!(fs::read(&source).unwrap(), original);
        assert_eq!(fs::read(&backup).unwrap(), original);
        assert!(!fs::read(&source).unwrap().starts_with(ENCRYPTED_DATABASE_MAGIC));
    }

    #[test]
    fn encrypted_identity_store_is_bound_to_installation_context() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("identity.db");
        let store = IdentityStore::open_encrypted(
            path.clone(), Arc::new(IdentityTestKeys), "installation-one"
        ).unwrap();
        create_user(&store);
        drop(store);

        assert!(IdentityStore::open_encrypted(
            path.clone(), Arc::new(IdentityTestKeys), "installation-two"
        ).is_err());
    }
}

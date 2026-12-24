//! Durable Rust identity and scoped role-assignment store.
//!
//! Passwords are stored only as validated Argon2id PHC hashes. Role assignments
//! are authoritative server-side records; callers must never populate them
//! from browser claims. This module owns durable session tokens, credential
//! verification and revocation. The Engineering Host owns HTTP login/logout
//! endpoints and applies a bounded in-process account-keyed failure throttle.

use crate::{
    audit::{AuditChain, AuditError, AuditEvent},
    identity::{hash_password, PasswordHashRecord},
    rbac::{role_permissions, Scope},
};
use fs2::FileExt;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
const DATABASE_SCHEMA_VERSION: u16 = 1;
const MAX_DATABASE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_USERS: usize = 100_000;
const MAX_ROLE_ASSIGNMENTS: usize = 500_000;
const MAX_SESSIONS: usize = 500_000;
const MAX_AUDIT_OUTBOX_EVENTS: usize = 10_000;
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

#[derive(Clone, Debug, PartialEq, Eq)]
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
    // Added compatibly to schema v1: old databases deserialize this as empty.
    // Role grants remain ineffective while their event is still in this map.
    #[serde(default)]
    audit_outbox: BTreeMap<String, AuditEvent>,
}

impl Default for IdentityDatabase {
    fn default() -> Self {
        Self {
            schema_version: DATABASE_SCHEMA_VERSION,
            revision: 0,
            users: BTreeMap::new(),
            role_assignments: BTreeMap::new(),
            sessions: BTreeMap::new(),
            audit_outbox: BTreeMap::new(),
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
    AccessDenied,
    UnknownRole,
    UserDisabled,
    BootstrapAlreadyCompleted,
    RevisionExhausted,
    PasswordHash,
    Audit(AuditError),
}

impl fmt::Display for IdentityStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "identity store I/O error: {error}"),
            Self::Json(error) => write!(formatter, "identity store JSON error: {error}"),
            Self::UnsupportedSchema(version) => {
                write!(formatter, "unsupported identity database schema: {version}")
            }
            Self::Corrupt(reason) => {
                write!(formatter, "identity database integrity failure: {reason}")
            }
            Self::InvalidField(field) => write!(formatter, "invalid identity field: {field}"),
            Self::UserAlreadyExists => formatter.write_str("user already exists"),
            Self::UserNotFound => formatter.write_str("user not found"),
            Self::AssignmentAlreadyExists => formatter.write_str("role assignment already exists"),
            Self::AssignmentNotFound => formatter.write_str("role assignment not found"),
            Self::AccessDenied => formatter.write_str("role assignment permission denied"),
            Self::UnknownRole => formatter.write_str("unknown role identifier"),
            Self::UserDisabled => formatter.write_str("user account is disabled"),
            Self::BootstrapAlreadyCompleted => {
                formatter.write_str("initial administrator provisioning is already complete")
            }
            Self::RevisionExhausted => formatter.write_str("identity database revision exhausted"),
            Self::PasswordHash => formatter.write_str("stored password hash is invalid"),
            Self::Audit(error) => {
                write!(formatter, "identity audit outbox delivery failed: {error}")
            }
        }
    }
}

impl Error for IdentityStoreError {}

impl From<AuditError> for IdentityStoreError {
    fn from(error: AuditError) -> Self {
        Self::Audit(error)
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
        let file = options.open(lock_path)?;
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
    /// Returns whether any persisted assignment grants this permission.
    /// This is informational only; use require() before authorizing a resource.
    pub fn has_permission(&self, permission_id: &str) -> bool {
        !permission_id.trim().is_empty()
            && self
                .grants
                .iter()
                .any(|grant| grant.permission_id == permission_id || grant.permission_id == "*")
    }

    /// Require both explicit BACnet priority delegation and lease-management
    /// authority at the exact Station being modified. Point-write permission
    /// alone is deliberately insufficient.
    pub fn require_bacnet_lease_authority(
        &self,
        installation_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> Result<(), ScopedAccessDenied> {
        for permission_id in ["bacnet.priority.delegate", "bacnet.lease.manage"] {
            self.require(
                permission_id,
                Scope::Station,
                Some(installation_id),
                Some(project_id),
                Some(station_id),
            )?;
        }
        Ok(())
    }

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
            if !has_permission {
                return false;
            }
            let installation_matches = grant
                .installation_id
                .as_deref()
                .is_none_or(|id| id == "*" || installation_id == Some(id));
            match scope {
                Scope::Installation => {
                    grant.scope == RoleAssignmentScope::Installation
                        && installation_matches
                        && installation_id.is_some()
                }
                Scope::Project => {
                    installation_matches
                        && project_id.is_some()
                        && match grant.scope {
                            RoleAssignmentScope::Installation => true,
                            RoleAssignmentScope::Project => grant
                                .project_id
                                .as_deref()
                                .is_some_and(|id| id == "*" || project_id == Some(id)),
                            RoleAssignmentScope::Station => false,
                        }
                }
                Scope::Station => {
                    installation_matches
                        && project_id.is_some()
                        && station_id.is_some()
                        && match grant.scope {
                            RoleAssignmentScope::Installation => true,
                            RoleAssignmentScope::Project => grant
                                .project_id
                                .as_deref()
                                .is_some_and(|id| id == "*" || project_id == Some(id)),
                            RoleAssignmentScope::Station => {
                                grant
                                    .project_id
                                    .as_deref()
                                    .is_some_and(|id| id == "*" || project_id == Some(id))
                                    && grant
                                        .station_id
                                        .as_deref()
                                        .is_some_and(|id| id == "*" || station_id == Some(id))
                            }
                        }
                }
            }
        });
        if allowed {
            Ok(())
        } else {
            Err(ScopedAccessDenied::ScopeDenied)
        }
    }
}

#[derive(Clone, Debug)]
pub struct IdentityStore {
    path: PathBuf,
}

impl IdentityStore {
    /// Open an existing database or atomically initialize an empty v1 database.
    /// The caller must provide a dedicated private parent directory. Existing
    /// directory permissions are never changed as a side effect of opening.
    /// A corrupt or newer database is never reset or silently downgraded.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, IdentityStoreError> {
        let path = path.into();
        let parent = path
            .parent()
            .ok_or(IdentityStoreError::InvalidField("path"))?;
        fs::create_dir_all(parent)?;
        let store = Self { path };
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
            || database
                .users
                .values()
                .any(|user| user.username_key == username_key)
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

    /// Atomically create the first installation administrator.
    ///
    /// This is an offline provisioning operation, not an HTTP bootstrap path.
    /// It succeeds only while the identity database contains no users,
    /// assignments or sessions; the user and administrator grant are committed
    /// together so a partial bootstrap cannot strand the installation.
    pub fn bootstrap_first_system_administrator(
        &self,
        user_id: &str,
        username: &str,
        display_name: &str,
        password: &str,
        installation_id: &str,
        timestamp: &str,
    ) -> Result<UserSummary, IdentityStoreError> {
        validate_identifier("user_id", user_id)?;
        validate_identifier("installation_id", installation_id)?;
        validate_identifier("assigned_by", "offline-bootstrap")?;
        validate_display_name(display_name)?;
        validate_timestamp(timestamp)?;
        let username_key = normalize_username(username)?;
        if role_permissions("system_administrator").is_empty() {
            return Err(IdentityStoreError::UnknownRole);
        }
        let password_hash = hash_password(password)
            .map_err(|_| IdentityStoreError::InvalidField("password"))?
            .as_encoded()
            .to_owned();

        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        if !database.users.is_empty()
            || !database.role_assignments.is_empty()
            || !database.sessions.is_empty()
        {
            return Err(IdentityStoreError::BootstrapAlreadyCompleted);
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
        let assignment = RoleAssignment {
            assignment_id: "bootstrap-system-administrator".to_owned(),
            user_id: user_id.to_owned(),
            role_id: "system_administrator".to_owned(),
            scope: RoleAssignmentScope::Installation,
            installation_id: Some(installation_id.to_owned()),
            project_id: None,
            station_id: None,
            assigned_by: "offline-bootstrap".to_owned(),
            assigned_at: timestamp.to_owned(),
        };
        validate_assignment(&assignment)?;
        database.users.insert(user_id.to_owned(), record);
        database
            .role_assignments
            .insert(assignment.assignment_id.clone(), assignment);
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
            let user = database
                .users
                .get_mut(user_id)
                .ok_or(IdentityStoreError::UserNotFound)?;
            user.enabled = enabled;
            user.updated_at = timestamp.to_owned();
            summarize(user)
        };
        if !enabled {
            for session in database
                .sessions
                .values_mut()
                .filter(|session| session.user_id == user_id && session.revoked_at_unix.is_none())
            {
                session.revoked_at_unix = Some(session.last_seen_at_unix);
            }
        }
        self.commit_unlocked(database)?;
        Ok(summary)
    }

    /// Verify credentials and return the persisted user ID without exposing
    /// username-to-ID lookup as a separate authentication step.
    pub fn authenticate_password(
        &self,
        username: &str,
        password: &str,
    ) -> Result<Option<String>, IdentityStoreError> {
        let username_key = normalize_username(username)?;
        let (user_id, password_hash) = {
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
            (user.user_id.clone(), user.password_hash.clone())
        };
        let record = PasswordHashRecord::from_encoded(password_hash)
            .map_err(|_| IdentityStoreError::PasswordHash)?;
        if record.verify(password) {
            Ok(Some(user_id))
        } else {
            Ok(None)
        }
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

    /// Assign a role only when the persisted actor principal grants role.assign
    /// at the exact scope of the target assignment. The principal cannot be
    /// constructed by callers because its grant set is private.
    pub fn assign_role_authorized(
        &self,
        actor: &ScopedPrincipal,
        assignment: RoleAssignment,
    ) -> Result<(), IdentityStoreError> {
        validate_assignment(&assignment)?;
        if role_permissions(&assignment.role_id).is_empty() {
            return Err(IdentityStoreError::UnknownRole);
        }
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        // Never trust a previously-issued authorization snapshot for a
        // security mutation. Rebuild the actor's grants from the same locked
        // database revision that will receive the role change.
        let current_actor = principal_from_database(&database, &actor.user_id)?;
        require_role_assignment_authority(&current_actor, &assignment)?;
        if !database.users.contains_key(&assignment.user_id) {
            return Err(IdentityStoreError::UserNotFound);
        }
        if database
            .role_assignments
            .contains_key(&assignment.assignment_id)
        {
            return Err(IdentityStoreError::AssignmentAlreadyExists);
        }
        if database.role_assignments.len() >= MAX_ROLE_ASSIGNMENTS {
            return Err(IdentityStoreError::InvalidField("role_assignment_capacity"));
        }
        if database.audit_outbox.len() >= MAX_AUDIT_OUTBOX_EVENTS {
            return Err(IdentityStoreError::InvalidField("audit_outbox_capacity"));
        }
        let event = role_assignment_audit_event(&current_actor.user_id, &assignment);
        database
            .role_assignments
            .insert(assignment.assignment_id.clone(), assignment);
        database.audit_outbox.insert(event.event_id.clone(), event);
        self.commit_unlocked(database)
    }

    /// Revoke a role only when the persisted actor principal grants role.assign
    /// at the scope of the assignment being removed.
    pub fn revoke_role_authorized(
        &self,
        actor: &ScopedPrincipal,
        assignment_id: &str,
    ) -> Result<(), IdentityStoreError> {
        validate_identifier("assignment_id", assignment_id)?;
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        // Rehydrate the actor under the mutation lock so revoked or disabled
        // administrators cannot use a stale ScopedPrincipal snapshot.
        let current_actor = principal_from_database(&database, &actor.user_id)?;
        let assignment = database
            .role_assignments
            .get(assignment_id)
            .ok_or(IdentityStoreError::AssignmentNotFound)?;
        require_role_assignment_authority(&current_actor, assignment)?;
        if database.audit_outbox.len() >= MAX_AUDIT_OUTBOX_EVENTS {
            return Err(IdentityStoreError::InvalidField("audit_outbox_capacity"));
        }
        let event = role_revocation_audit_event(&current_actor.user_id, assignment);
        database.role_assignments.remove(assignment_id);
        database.audit_outbox.insert(event.event_id.clone(), event);
        self.commit_unlocked(database)
    }

    pub(crate) fn revoke_role(&self, assignment_id: &str) -> Result<(), IdentityStoreError> {
        validate_identifier("assignment_id", assignment_id)?;
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        if database.role_assignments.remove(assignment_id).is_none() {
            return Err(IdentityStoreError::AssignmentNotFound);
        }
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
        principal_from_database(&database, user_id)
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
        let idle_expires_at_unix = now_unix
            .checked_add(idle_ttl_secs)
            .ok_or(IdentityStoreError::InvalidField("session_ttl"))?;
        let absolute_expires_at_unix = now_unix
            .checked_add(absolute_ttl_secs)
            .ok_or(IdentityStoreError::InvalidField("session_ttl"))?;
        let mut token_bytes = [0u8; 32];
        let mut session_bytes = [0u8; 16];
        OsRng.fill_bytes(&mut token_bytes);
        OsRng.fill_bytes(&mut session_bytes);
        let token = hex_encode(&token_bytes);
        let session_id = hex_encode(&session_bytes);
        let token_sha256 = hex_encode(&Sha256::digest(token.as_bytes()));

        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        let user = database
            .users
            .get(user_id)
            .ok_or(IdentityStoreError::UserNotFound)?;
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
        database.sessions.insert(
            session_id.clone(),
            SessionRecord {
                session_id: session_id.clone(),
                user_id: user_id.to_owned(),
                token_sha256,
                created_at_unix: now_unix,
                last_seen_at_unix: now_unix,
                idle_expires_at_unix,
                absolute_expires_at_unix,
                revoked_at_unix: None,
            },
        );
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
        if token.len() != 64
            || !token.bytes().all(|byte| byte.is_ascii_hexdigit())
            || idle_ttl_secs == 0
        {
            return Ok(None);
        }
        let token_sha256 = hex_encode(&Sha256::digest(token.as_bytes()));
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        let matching_id = database.sessions.iter().find_map(|(id, session)| {
            let equal = session
                .token_sha256
                .as_bytes()
                .ct_eq(token_sha256.as_bytes());
            bool::from(equal).then(|| id.clone())
        });
        let Some(session_id) = matching_id else {
            return Ok(None);
        };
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
        let user = database
            .users
            .get(&user_id)
            .ok_or(IdentityStoreError::Corrupt("session user missing"))?;
        if !user.enabled {
            return Ok(None);
        }

        // Do not fsync the identity database on every authenticated HTTP request.
        // Refresh at most once per quarter of the idle TTL; expiry is still checked
        // on every request and the absolute deadline is never extended.
        let refresh_interval = (idle_ttl_secs / 4).max(1);
        if now_unix.saturating_sub(last_seen_at) < refresh_interval {
            return Ok(Some(user_id));
        }

        let next_idle = now_unix
            .checked_add(idle_ttl_secs)
            .ok_or(IdentityStoreError::InvalidField("session_ttl"))?
            .min(absolute_expiry);
        let session = database
            .sessions
            .get_mut(&session_id)
            .expect("matched session exists");
        session.last_seen_at_unix = now_unix;
        session.idle_expires_at_unix = next_idle;
        self.commit_unlocked(database)?;
        Ok(Some(user_id))
    }

    /// Validate a bearer token without changing idle expiry or writing the identity database.
    /// Runtime command admission uses this read-only form so it cannot invent or
    /// extend the Core login policy's idle timeout.
    pub fn validate_session_read_only(
        &self,
        token: &str,
        now_unix: u64,
    ) -> Result<Option<String>, IdentityStoreError> {
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let token_sha256 = hex_encode(&Sha256::digest(token.as_bytes()));
        let _lock = StoreLock::acquire(&self.path)?;
        let database = self.load_unlocked()?;
        let user_id = database.sessions.values().find_map(|session| {
            let equal = session
                .token_sha256
                .as_bytes()
                .ct_eq(token_sha256.as_bytes());
            bool::from(equal).then(|| session.user_id.clone())
        });
        let Some(user_id) = user_id else {
            return Ok(None);
        };
        let session = database
            .sessions
            .values()
            .find(|session| {
                session.user_id == user_id && {
                    let equal = session
                        .token_sha256
                        .as_bytes()
                        .ct_eq(token_sha256.as_bytes());
                    bool::from(equal)
                }
            })
            .ok_or(IdentityStoreError::Corrupt("matched session disappeared"))?;
        if session.revoked_at_unix.is_some()
            || session.idle_expires_at_unix <= now_unix
            || session.absolute_expires_at_unix <= now_unix
        {
            return Ok(None);
        }
        let user = database
            .users
            .get(&user_id)
            .ok_or(IdentityStoreError::Corrupt("session user missing"))?;
        if !user.enabled {
            return Ok(None);
        }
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
            let equal = session
                .token_sha256
                .as_bytes()
                .ct_eq(token_sha256.as_bytes());
            bool::from(equal).then(|| id.clone())
        });
        let Some(session_id) = matching_id else {
            return Ok(false);
        };
        let session = database
            .sessions
            .get_mut(&session_id)
            .expect("matched session exists");
        if session.revoked_at_unix.is_some() {
            return Ok(false);
        }
        session.revoked_at_unix = Some(now_unix);
        self.commit_unlocked(database)?;
        Ok(true)
    }

    pub fn revoke_user_sessions(
        &self,
        user_id: &str,
        now_unix: u64,
    ) -> Result<usize, IdentityStoreError> {
        validate_identifier("user_id", user_id)?;
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        if !database.users.contains_key(user_id) {
            return Err(IdentityStoreError::UserNotFound);
        }
        let mut revoked = 0;
        for session in database
            .sessions
            .values_mut()
            .filter(|session| session.user_id == user_id && session.revoked_at_unix.is_none())
        {
            session.revoked_at_unix = Some(now_unix);
            revoked += 1;
        }
        if revoked > 0 {
            self.commit_unlocked(database)?;
        }
        Ok(revoked)
    }

    /// Deliver role-mutation audit events idempotently, then acknowledge them
    /// in the same identity database. A crash between append and acknowledgement
    /// safely retries because AuditChain::append is idempotent by event_id.
    pub fn flush_audit_outbox(&self, audit: &AuditChain) -> Result<usize, IdentityStoreError> {
        let _lock = StoreLock::acquire(&self.path)?;
        let mut database = self.load_unlocked()?;
        if database.audit_outbox.is_empty() {
            return Ok(0);
        }
        let pending: Vec<AuditEvent> = database.audit_outbox.values().cloned().collect();
        for event in &pending {
            audit.append(event.clone())?;
        }
        let delivered = pending.len();
        database.audit_outbox.clear();
        self.commit_unlocked(database)?;
        Ok(delivered)
    }

    pub fn pending_audit_outbox_len(&self) -> Result<usize, IdentityStoreError> {
        let _lock = StoreLock::acquire(&self.path)?;
        Ok(self.load_unlocked()?.audit_outbox.len())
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
        Ok(database
            .role_assignments
            .values()
            .filter(|assignment| assignment.user_id == user_id)
            .cloned()
            .collect())
    }

    fn load_unlocked(&self) -> Result<IdentityDatabase, IdentityStoreError> {
        let metadata = fs::metadata(&self.path)?;
        verify_private_file_permissions(&metadata)?;
        if metadata.len() > MAX_DATABASE_BYTES {
            return Err(IdentityStoreError::Corrupt("database exceeds size limit"));
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        File::open(&self.path)?.read_to_end(&mut bytes)?;
        let database: IdentityDatabase = serde_json::from_slice(&bytes)?;
        validate_database(&database)?;
        Ok(database)
    }

    fn commit_unlocked(&self, mut database: IdentityDatabase) -> Result<(), IdentityStoreError> {
        database.revision = database
            .revision
            .checked_add(1)
            .ok_or(IdentityStoreError::RevisionExhausted)?;
        validate_database(&database)?;
        self.write_unlocked(&database, false)
    }

    fn write_unlocked(
        &self,
        database: &IdentityDatabase,
        create_new: bool,
    ) -> Result<(), IdentityStoreError> {
        let bytes = serde_json::to_vec(database)?;
        if bytes.len() as u64 > MAX_DATABASE_BYTES {
            return Err(IdentityStoreError::InvalidField("database_capacity"));
        }
        atomic_replace(&self.path, &bytes, create_new)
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
        return Err(IdentityStoreError::UnsupportedSchema(
            database.schema_version,
        ));
    }
    if database.users.len() > MAX_USERS
        || database.role_assignments.len() > MAX_ROLE_ASSIGNMENTS
        || database.sessions.len() > MAX_SESSIONS
        || database.audit_outbox.len() > MAX_AUDIT_OUTBOX_EVENTS
    {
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
            return Err(IdentityStoreError::Corrupt(
                "invalid role assignment reference",
            ));
        }
    }
    for (key, event) in &database.audit_outbox {
        if key != &event.event_id
            || (event.action != "role.assign" && event.action != "role.revoke")
        {
            return Err(IdentityStoreError::Corrupt("invalid audit outbox event"));
        }
    }
    for (key, session) in &database.sessions {
        if key != &session.session_id
            || !database.users.contains_key(&session.user_id)
            || session.token_sha256.len() != 64
            || !session
                .token_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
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
            assignment
                .installation_id
                .as_deref()
                .is_some_and(valid_identifier_value)
                && assignment.project_id.is_none()
                && assignment.station_id.is_none()
        }
        RoleAssignmentScope::Project => {
            assignment
                .installation_id
                .as_deref()
                .is_none_or(valid_identifier_value)
                && assignment
                    .project_id
                    .as_deref()
                    .is_some_and(valid_identifier_value)
                && assignment.station_id.is_none()
        }
        RoleAssignmentScope::Station => {
            assignment
                .installation_id
                .as_deref()
                .is_none_or(valid_identifier_value)
                && assignment
                    .project_id
                    .as_deref()
                    .is_some_and(valid_identifier_value)
                && assignment
                    .station_id
                    .as_deref()
                    .is_some_and(valid_identifier_value)
        }
    };
    if valid {
        Ok(())
    } else {
        Err(IdentityStoreError::InvalidField("assignment_scope"))
    }
}

fn role_assignment_audit_event(actor_id: &str, assignment: &RoleAssignment) -> AuditEvent {
    let mut nonce = [0u8; 16];
    OsRng.fill_bytes(&mut nonce);
    AuditEvent {
        event_id: format!(
            "role-assigned:{}:{}",
            assignment.assignment_id,
            hex_encode(&nonce)
        ),
        occurred_at: assignment.assigned_at.clone(),
        actor_id: actor_id.to_owned(),
        action: "role.assign".to_owned(),
        resource_type: "role_assignment".to_owned(),
        resource_id: assignment.assignment_id.clone(),
        outcome: "success".to_owned(),
        details: json!({
            "user_id": assignment.user_id.clone(),
            "role_id": assignment.role_id.clone(),
            "scope": assignment.scope,
            "installation_id": assignment.installation_id.clone(),
            "project_id": assignment.project_id.clone(),
            "station_id": assignment.station_id.clone()
        }),
    }
}

fn role_revocation_audit_event(actor_id: &str, assignment: &RoleAssignment) -> AuditEvent {
    let occurred_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string();
    let mut nonce = [0u8; 16];
    OsRng.fill_bytes(&mut nonce);
    AuditEvent {
        event_id: format!(
            "role-revoked:{}:{}",
            assignment.assignment_id,
            hex_encode(&nonce)
        ),
        occurred_at,
        actor_id: actor_id.to_owned(),
        action: "role.revoke".to_owned(),
        resource_type: "role_assignment".to_owned(),
        resource_id: assignment.assignment_id.clone(),
        outcome: "success".to_owned(),
        details: json!({
            "user_id": assignment.user_id,
            "role_id": assignment.role_id,
            "scope": assignment.scope,
            "installation_id": assignment.installation_id,
            "project_id": assignment.project_id,
            "station_id": assignment.station_id
        }),
    }
}

fn principal_from_database(
    database: &IdentityDatabase,
    user_id: &str,
) -> Result<ScopedPrincipal, IdentityStoreError> {
    let user = database
        .users
        .get(user_id)
        .ok_or(IdentityStoreError::UserNotFound)?;
    if !user.enabled {
        return Err(IdentityStoreError::UserDisabled);
    }

    let mut grants = Vec::new();
    for assignment in database.role_assignments.values().filter(|item| {
        item.user_id == user_id
            && !database.audit_outbox.values().any(|event| {
                event.action == "role.assign" && event.resource_id == item.assignment_id
            })
    }) {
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
    Ok(ScopedPrincipal {
        user_id: user_id.to_owned(),
        grants,
    })
}

fn require_role_assignment_authority(
    actor: &ScopedPrincipal,
    assignment: &RoleAssignment,
) -> Result<(), IdentityStoreError> {
    let scope = match assignment.scope {
        RoleAssignmentScope::Installation => Scope::Installation,
        RoleAssignmentScope::Project => Scope::Project,
        RoleAssignmentScope::Station => Scope::Station,
    };
    actor
        .require(
            "role.assign",
            scope,
            assignment.installation_id.as_deref(),
            assignment.project_id.as_deref(),
            assignment.station_id.as_deref(),
        )
        .map_err(|_| IdentityStoreError::AccessDenied)
}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), IdentityStoreError> {
    if valid_identifier_value(value) {
        Ok(())
    } else {
        Err(IdentityStoreError::InvalidField(field))
    }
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
        || !username
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._@+-".contains(&byte))
    {
        return Err(IdentityStoreError::InvalidField("username"));
    }
    Ok(username.to_ascii_lowercase())
}

fn sibling_path(path: &Path, suffix: &str) -> Result<PathBuf, IdentityStoreError> {
    let name = path
        .file_name()
        .ok_or(IdentityStoreError::InvalidField("path"))?;
    let mut name = name.to_os_string();
    name.push(suffix);
    Ok(path.with_file_name(name))
}

fn atomic_replace(target: &Path, bytes: &[u8], create_new: bool) -> Result<(), IdentityStoreError> {
    let parent = target
        .parent()
        .ok_or(IdentityStoreError::InvalidField("path"))?;
    let name = target
        .file_name()
        .ok_or(IdentityStoreError::InvalidField("path"))?
        .to_string_lossy();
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
            Ok(file) => {
                selected = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(IdentityStoreError::Io(error)),
        }
    }
    let (temporary, mut file) =
        selected.ok_or(IdentityStoreError::Corrupt("temporary allocation failed"))?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if create_new && target.exists() {
            return Err(IdentityStoreError::Corrupt(
                "database appeared during initialization",
            ));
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
        MoveFileExW(
            source_wide.as_ptr(),
            target_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(IdentityStoreError::Io(std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), IdentityStoreError> {
    File::open(path)?.sync_all()?;
    Ok(())
}

#[cfg(windows)]
fn sync_directory(_path: &Path) -> Result<(), IdentityStoreError> {
    Ok(())
}

#[cfg(unix)]
fn verify_private_file_permissions(metadata: &fs::Metadata) -> Result<(), IdentityStoreError> {
    use std::os::unix::fs::PermissionsExt;
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(IdentityStoreError::Corrupt(
            "identity database permissions are too broad",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn verify_private_file_permissions(_metadata: &fs::Metadata) -> Result<(), IdentityStoreError> {
    Ok(())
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

    fn new_store() -> (tempfile::TempDir, IdentityStore) {
        let directory = tempdir().unwrap();
        let store = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        (directory, store)
    }

    fn create_user(store: &IdentityStore) {
        store
            .bootstrap_first_system_administrator(
                "admin-1",
                "admin.one",
                "Admin One",
                "IndustrialAVIC2026",
                "installation-1",
                "2026-12-11T00:00:00Z",
            )
            .unwrap();
        store
            .create_user(
                "user-1",
                "Engineer.One",
                "Engineer One",
                "IndustrialAVIC2026",
                "2026-12-11T00:00:00Z",
            )
            .unwrap();
    }

    /// Seed roles through the same scoped authorization path used in
    /// production. Flush the fixture grant's audit event so each test can
    /// assert only the audit effects of the operation under test.
    fn assign_role(
        store: &IdentityStore,
        assignment: RoleAssignment,
    ) -> Result<(), IdentityStoreError> {
        let actor = store.principal_for_user("admin-1")?;
        store.assign_role_authorized(&actor, assignment)?;
        let audit = AuditChain::open(store.path.parent().unwrap().join("fixture-audit.jsonl"))?;
        store.flush_audit_outbox(&audit)?;
        Ok(())
    }

    #[test]
    fn creates_user_and_verifies_password_without_exposing_hash() {
        let (_directory, store) = new_store();
        let summary = store
            .create_user(
                "user-1",
                "Engineer.One",
                "Engineer One",
                "IndustrialAVIC2026",
                "2026-12-11T00:00:00Z",
            )
            .unwrap();
        assert_eq!(summary.username, "Engineer.One");
        assert!(store
            .verify_password("engineer.one", "IndustrialAVIC2026")
            .unwrap());
        assert!(!store
            .verify_password("ENGINEER.ONE", "wrong password")
            .unwrap());
    }

    #[test]
    fn persists_role_assignment_and_builds_project_scoped_principal() {
        let (_directory, store) = new_store();
        create_user(&store);
        assign_role(&store, assignment(RoleAssignmentScope::Project)).unwrap();
        let principal = store.principal_for_user("user-1").unwrap();
        assert!(principal
            .require(
                "point.read",
                Scope::Project,
                Some("installation-1"),
                Some("project-1"),
                None
            )
            .is_ok());
        assert!(principal
            .require(
                "point.read",
                Scope::Project,
                Some("installation-1"),
                Some("project-2"),
                None
            )
            .is_err());
    }

    #[test]
    fn station_role_does_not_grant_another_station_or_project() {
        let (_directory, store) = new_store();
        create_user(&store);
        assign_role(&store, assignment(RoleAssignmentScope::Station)).unwrap();
        let principal = store.principal_for_user("user-1").unwrap();
        assert!(principal
            .require(
                "point.read",
                Scope::Station,
                Some("installation-1"),
                Some("project-1"),
                Some("station-1")
            )
            .is_ok());
        assert!(principal
            .require(
                "point.read",
                Scope::Station,
                Some("installation-1"),
                Some("project-1"),
                Some("station-2")
            )
            .is_err());
        assert!(principal
            .require(
                "point.read",
                Scope::Project,
                Some("installation-1"),
                Some("project-1"),
                None
            )
            .is_err());
    }

    #[test]
    fn station_role_permission_cannot_be_promoted_by_separate_project_assignment() {
        let (_directory, store) = new_store();
        create_user(&store);
        let mut project_viewer = assignment(RoleAssignmentScope::Project);
        project_viewer.assignment_id = "project-viewer".into();
        project_viewer.role_id = "viewer".into();
        assign_role(&store, project_viewer).unwrap();
        let mut station_engineer = assignment(RoleAssignmentScope::Station);
        station_engineer.assignment_id = "station-engineer".into();
        assign_role(&store, station_engineer).unwrap();
        let principal = store.principal_for_user("user-1").unwrap();
        // viewer has point.read at Project scope, but logic.edit comes only
        // from the Station engineer assignment and must remain Station-scoped.
        assert!(principal
            .require(
                "point.read",
                Scope::Project,
                Some("installation-1"),
                Some("project-1"),
                None
            )
            .is_ok());
        assert!(principal
            .require(
                "logic.edit",
                Scope::Project,
                Some("installation-1"),
                Some("project-1"),
                None
            )
            .is_err());
        assert!(principal
            .require(
                "logic.edit",
                Scope::Station,
                Some("installation-1"),
                Some("project-1"),
                Some("station-1")
            )
            .is_ok());
    }

    #[test]
    fn read_only_session_validation_never_refreshes_idle_expiry() {
        let (_directory, store) = new_store();
        create_user(&store);
        let issued = store.create_session("user-1", 1_000, 300, 3_600).unwrap();
        let revision = store.revision().unwrap();
        assert_eq!(
            store
                .validate_session_read_only(&issued.token, 1_075)
                .unwrap()
                .as_deref(),
            Some("user-1")
        );
        assert_eq!(store.revision().unwrap(), revision);
        assert!(store
            .validate_session_read_only(&issued.token, 1_300)
            .unwrap()
            .is_none());
        assert!(store.revoke_session(&issued.token, 1_200).unwrap());
        assert!(store
            .validate_session_read_only(&issued.token, 1_201)
            .unwrap()
            .is_none());
    }

    #[test]
    fn session_token_survives_reopen_but_only_digest_is_persisted() {
        let (directory, store) = new_store();
        create_user(&store);
        let issued = store.create_session("user-1", 1_000, 300, 3_600).unwrap();
        assert_eq!(
            store
                .validate_session(&issued.token, 1_100, 300)
                .unwrap()
                .as_deref(),
            Some("user-1")
        );
        drop(store);
        let reopened = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        assert_eq!(
            reopened
                .validate_session(&issued.token, 1_200, 300)
                .unwrap()
                .as_deref(),
            Some("user-1")
        );
        let raw = fs::read_to_string(directory.path().join("identity.json")).unwrap();
        assert!(!raw.contains(&issued.token));
    }

    #[test]
    fn session_validation_throttles_durable_idle_refreshes() {
        let (_directory, store) = new_store();
        create_user(&store);
        let issued = store.create_session("user-1", 1_000, 300, 3_600).unwrap();
        let issued_revision = store.revision().unwrap();

        // Validation remains successful, but an early request does not rewrite
        // the database or force an fsync.
        assert_eq!(
            store
                .validate_session(&issued.token, 1_010, 300)
                .unwrap()
                .as_deref(),
            Some("user-1")
        );
        assert_eq!(store.revision().unwrap(), issued_revision);

        // At one quarter of the idle TTL the idle deadline is durably refreshed.
        assert_eq!(
            store
                .validate_session(&issued.token, 1_075, 300)
                .unwrap()
                .as_deref(),
            Some("user-1")
        );
        assert_eq!(store.revision().unwrap(), issued_revision + 1);

        // The refreshed idle deadline is 1_375 and is enforced exactly.
        assert!(store
            .validate_session(&issued.token, 1_375, 300)
            .unwrap()
            .is_none());
    }

    #[test]
    fn session_idle_and_absolute_expiry_are_enforced() {
        let (_directory, store) = new_store();
        create_user(&store);
        let issued = store.create_session("user-1", 1_000, 100, 200).unwrap();
        assert!(store
            .validate_session(&issued.token, 1_100, 100)
            .unwrap()
            .is_none());
        let second = store.create_session("user-1", 2_000, 100, 200).unwrap();
        assert!(store
            .validate_session(&second.token, 2_050, 100)
            .unwrap()
            .is_some());
        assert!(store
            .validate_session(&second.token, 2_201, 100)
            .unwrap()
            .is_none());
    }

    #[test]
    fn session_revoke_and_user_disable_invalidate_existing_tokens() {
        let (_directory, store) = new_store();
        create_user(&store);
        let first = store.create_session("user-1", 1_000, 300, 3_600).unwrap();
        assert!(store.revoke_session(&first.token, 1_001).unwrap());
        assert!(store
            .validate_session(&first.token, 1_002, 300)
            .unwrap()
            .is_none());
        let second = store.create_session("user-1", 2_000, 300, 3_600).unwrap();
        store
            .set_user_enabled("user-1", false, "2026-12-11T00:01:00Z")
            .unwrap();
        assert!(store
            .validate_session(&second.token, 2_001, 300)
            .unwrap()
            .is_none());
    }

    #[test]
    fn bacnet_lease_authority_requires_both_permissions_at_exact_station_scope() {
        let (_directory, store) = new_store();
        create_user(&store);

        let mut engineer = assignment(RoleAssignmentScope::Station);
        engineer.role_id = "engineer".to_owned();
        assign_role(&store, engineer).unwrap();
        let engineer_principal = store.principal_for_user("user-1").unwrap();
        assert!(matches!(
            engineer_principal.require_bacnet_lease_authority(
                "installation-1",
                "project-A",
                "station-A"
            ),
            Err(ScopedAccessDenied::MissingPermission | ScopedAccessDenied::ScopeDenied)
        ));

        let (_directory, security_store) = new_store();
        create_user(&security_store);
        let mut security_admin = assignment(RoleAssignmentScope::Station);
        security_admin.role_id = "avic_security_admin".to_owned();
        assign_role(&security_store, security_admin).unwrap();
        let principal = security_store.principal_for_user("user-1").unwrap();
        assert!(principal
            .require_bacnet_lease_authority("install-A", "project-A", "station-A")
            .is_ok());
        assert_eq!(
            principal.require_bacnet_lease_authority("install-A", "project-A", "station-B"),
            Err(ScopedAccessDenied::ScopeDenied)
        );
        assert_eq!(
            principal.require_bacnet_lease_authority("install-A", "project-B", "station-A"),
            Err(ScopedAccessDenied::ScopeDenied)
        );
        assert_eq!(
            principal.require_bacnet_lease_authority("install-B", "project-A", "station-A"),
            Err(ScopedAccessDenied::ScopeDenied)
        );
    }

    #[test]
    fn role_assignment_authorization_is_required_at_target_scope() {
        let (_directory, store) = new_store();
        create_user(&store);
        let engineer = assignment(RoleAssignmentScope::Station);
        assign_role(&store, engineer.clone()).unwrap();
        let engineer_actor = store.principal_for_user("user-1").unwrap();
        store
            .create_user(
                "user-2",
                "operator.two",
                "Operator Two",
                "IndustrialAVIC2026",
                "2026-12-23T00:02:00Z",
            )
            .unwrap();
        let mut unauthorized = engineer;
        unauthorized.assignment_id = "unauthorized-second-grant".into();
        unauthorized.user_id = "user-2".into();
        assert!(matches!(
            store.assign_role_authorized(&engineer_actor, unauthorized),
            Err(IdentityStoreError::AccessDenied)
        ));
        assert!(store
            .role_assignments_for_user("user-2")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn role_grant_is_not_effective_until_its_audit_event_is_durable() {
        let (_directory, store) = new_store();
        create_user(&store);
        let mut administrator = assignment(RoleAssignmentScope::Installation);
        administrator.assignment_id = "administrator-grant".into();
        administrator.role_id = "system_administrator".into();
        assign_role(&store, administrator).unwrap();
        let actor = store.principal_for_user("user-1").unwrap();

        store
            .create_user(
                "user-2",
                "operator.two",
                "Operator Two",
                "IndustrialAVIC2026",
                "2026-12-23T00:02:00Z",
            )
            .unwrap();
        let mut grant = assignment(RoleAssignmentScope::Station);
        grant.assignment_id = "pending-station-grant".into();
        grant.user_id = "user-2".into();
        store.assign_role_authorized(&actor, grant).unwrap();

        assert_eq!(store.pending_audit_outbox_len().unwrap(), 1);
        assert!(store
            .principal_for_user("user-2")
            .unwrap()
            .grants
            .is_empty());

        let audit = AuditChain::open(_directory.path().join("audit.jsonl")).unwrap();
        assert_eq!(store.flush_audit_outbox(&audit).unwrap(), 1);
        assert_eq!(store.pending_audit_outbox_len().unwrap(), 0);
        assert_eq!(audit.verify().unwrap().records, 1);
        assert!(!store
            .principal_for_user("user-2")
            .unwrap()
            .grants
            .is_empty());
    }

    #[test]
    fn pending_role_audit_outbox_survives_identity_store_restart() {
        let (directory, store) = new_store();
        create_user(&store);
        let mut administrator = assignment(RoleAssignmentScope::Installation);
        administrator.assignment_id = "administrator-grant".into();
        administrator.role_id = "system_administrator".into();
        assign_role(&store, administrator).unwrap();
        let actor = store.principal_for_user("user-1").unwrap();
        store
            .create_user(
                "user-2",
                "operator.two",
                "Operator Two",
                "IndustrialAVIC2026",
                "2026-12-23T00:02:00Z",
            )
            .unwrap();

        let mut grant = assignment(RoleAssignmentScope::Station);
        grant.assignment_id = "restart-pending-grant".into();
        grant.user_id = "user-2".into();
        store.assign_role_authorized(&actor, grant).unwrap();
        assert_eq!(store.pending_audit_outbox_len().unwrap(), 1);
        drop(store);

        let reopened = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        assert_eq!(reopened.pending_audit_outbox_len().unwrap(), 1);
        assert!(reopened
            .principal_for_user("user-2")
            .unwrap()
            .grants
            .is_empty());

        let audit = AuditChain::open(directory.path().join("audit.jsonl")).unwrap();
        assert_eq!(reopened.flush_audit_outbox(&audit).unwrap(), 1);
        assert!(!reopened
            .principal_for_user("user-2")
            .unwrap()
            .grants
            .is_empty());
        assert_eq!(audit.verify().unwrap().records, 1);
    }

    #[test]
    fn role_revocation_takes_effect_immediately_and_is_audited() {
        let (directory, store) = new_store();
        create_user(&store);
        let mut administrator = assignment(RoleAssignmentScope::Installation);
        administrator.assignment_id = "administrator-grant".into();
        administrator.role_id = "system_administrator".into();
        assign_role(&store, administrator).unwrap();
        let actor = store.principal_for_user("user-1").unwrap();

        let mut target = assignment(RoleAssignmentScope::Station);
        target.assignment_id = "revoked-station-grant".into();
        assign_role(&store, target.clone()).unwrap();
        store
            .revoke_role_authorized(&actor, "revoked-station-grant")
            .unwrap();
        assert!(store
            .principal_for_user("user-1")
            .unwrap()
            .has_permission("role.assign"));
        assert!(store
            .role_assignments_for_user("user-1")
            .unwrap()
            .iter()
            .all(|item| item.assignment_id != "revoked-station-grant"));
        assert_eq!(store.pending_audit_outbox_len().unwrap(), 1);

        let audit = AuditChain::open(directory.path().join("audit.jsonl")).unwrap();
        assert_eq!(store.flush_audit_outbox(&audit).unwrap(), 1);
        let verified = audit.verify().unwrap();
        assert_eq!(verified.records, 1);
    }

    #[test]
    fn audit_outbox_retry_is_idempotent_after_append_before_acknowledgement() {
        let (directory, store) = new_store();
        create_user(&store);
        let mut administrator = assignment(RoleAssignmentScope::Installation);
        administrator.assignment_id = "administrator-grant".into();
        administrator.role_id = "system_administrator".into();
        assign_role(&store, administrator).unwrap();
        let actor = store.principal_for_user("user-1").unwrap();
        store
            .create_user(
                "user-2",
                "operator.two",
                "Operator Two",
                "IndustrialAVIC2026",
                "2026-12-23T00:02:00Z",
            )
            .unwrap();
        let mut grant = assignment(RoleAssignmentScope::Station);
        grant.assignment_id = "pending-station-grant".into();
        grant.user_id = "user-2".into();
        store.assign_role_authorized(&actor, grant).unwrap();

        let audit = AuditChain::open(directory.path().join("audit.jsonl")).unwrap();
        let pending = {
            let _lock = StoreLock::acquire(&store.path).unwrap();
            store
                .load_unlocked()
                .unwrap()
                .audit_outbox
                .values()
                .next()
                .unwrap()
                .clone()
        };
        audit.append(pending).unwrap(); // Simulate crash before outbox acknowledgement.
        assert_eq!(store.flush_audit_outbox(&audit).unwrap(), 1);
        assert_eq!(audit.verify().unwrap().records, 1);
    }

    #[test]
    fn stale_role_assignment_principal_cannot_mutate_roles_after_authority_revocation() {
        let (_directory, store) = new_store();
        create_user(&store);
        store
            .create_user(
                "user-2",
                "operator.two",
                "Operator Two",
                "IndustrialAVIC2026",
                "2026-12-23T00:02:00Z",
            )
            .unwrap();

        let mut administrator = assignment(RoleAssignmentScope::Installation);
        administrator.assignment_id = "administrator-grant".into();
        administrator.role_id = "system_administrator".into();
        assign_role(&store, administrator).unwrap();
        let stale_actor = store.principal_for_user("user-1").unwrap();

        let mut target = assignment(RoleAssignmentScope::Station);
        target.assignment_id = "target-station-grant".into();
        target.user_id = "user-2".into();
        assign_role(&store, target.clone()).unwrap();

        // Revoke the actor's authority after its principal snapshot was issued.
        store.revoke_role("administrator-grant").unwrap();

        let mut attempted = target.clone();
        attempted.assignment_id = "stale-actor-new-grant".into();
        assert!(matches!(
            store.assign_role_authorized(&stale_actor, attempted),
            Err(IdentityStoreError::AccessDenied)
        ));
        assert!(matches!(
            store.revoke_role_authorized(&stale_actor, "target-station-grant"),
            Err(IdentityStoreError::AccessDenied)
        ));
        assert_eq!(
            store.role_assignments_for_user("user-2").unwrap(),
            vec![target]
        );
    }

    #[test]
    fn first_system_administrator_bootstrap_is_atomic_and_one_time() {
        let (_directory, store) = new_store();
        let user = store
            .bootstrap_first_system_administrator(
                "first-admin",
                "first.admin",
                "First Administrator",
                "IndustrialAVIC2026",
                "install-A",
                "2026-12-23T00:00:00Z",
            )
            .unwrap();
        assert_eq!(user.user_id, "first-admin");
        assert_eq!(
            store
                .authenticate_password("FIRST.ADMIN", "IndustrialAVIC2026")
                .unwrap()
                .as_deref(),
            Some("first-admin")
        );
        assert_eq!(
            store
                .role_assignments_for_user("first-admin")
                .unwrap()
                .len(),
            1
        );
        let principal = store.principal_for_user("first-admin").unwrap();
        assert!(principal.has_permission("point.write"));

        assert!(matches!(
            store.bootstrap_first_system_administrator(
                "second-admin",
                "second.admin",
                "Second Administrator",
                "IndustrialAVIC2027",
                "install-A",
                "2026-12-23T00:01:00Z",
            ),
            Err(IdentityStoreError::BootstrapAlreadyCompleted)
        ));
    }

    #[test]
    fn disabled_user_cannot_build_a_principal_or_verify_password() {
        let (_directory, store) = new_store();
        create_user(&store);
        store
            .set_user_enabled("user-1", false, "2026-12-11T00:01:00Z")
            .unwrap();
        assert!(matches!(
            store.principal_for_user("user-1"),
            Err(IdentityStoreError::UserDisabled)
        ));
        assert!(matches!(
            store.verify_password("Engineer.One", "IndustrialAVIC2026"),
            Err(IdentityStoreError::UserDisabled)
        ));
    }

    #[test]
    fn duplicate_usernames_are_case_insensitive_and_unknown_roles_fail_closed() {
        let (_directory, store) = new_store();
        create_user(&store);
        assert!(matches!(
            store.create_user(
                "user-2",
                "ENGINEER.ONE",
                "Second",
                "IndustrialAVIC2027",
                "2026-12-11T00:00:00Z"
            ),
            Err(IdentityStoreError::UserAlreadyExists)
        ));
        let mut unknown = assignment(RoleAssignmentScope::Project);
        unknown.role_id = "browser_admin".into();
        assert!(matches!(
            assign_role(&store, unknown),
            Err(IdentityStoreError::UnknownRole)
        ));
    }

    #[test]
    fn store_reopens_with_accounts_and_role_assignments_intact() {
        let (directory, store) = new_store();
        create_user(&store);
        assign_role(&store, assignment(RoleAssignmentScope::Project)).unwrap();
        drop(store);
        let reopened = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        assert_eq!(
            reopened.role_assignments_for_user("user-1").unwrap().len(),
            1
        );
        assert!(reopened
            .verify_password("Engineer.One", "IndustrialAVIC2026")
            .unwrap());
    }
}

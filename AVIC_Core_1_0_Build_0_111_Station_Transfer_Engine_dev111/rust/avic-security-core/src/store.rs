//! Durable local user/session repository.
//!
//! This store persists only password PHC verifiers and one-way session/CSRF
//! token digests. Bearer tokens are never accepted by persistence methods
//! except transiently for lookup/touch/revoke and are never written to disk.
//! The file lock serializes all operations across processes on a local
//! filesystem. Network-filesystem semantics are not claimed.

use crate::{
    hash_bootstrap_challenge_token, hash_session_token,
    rbac::{
        authorize, AuthenticatedPrincipal, AuthorizationDecision, AuthorizationScope, PermissionId,
        RoleDefinition, RoleGrant, RoleId,
    },
    PasswordVerifierString, SecretToken, SecurityError, SessionRecord, SessionValidity, TokenHash,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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
const MAX_AUDIT_RECORDS: usize = 1_000_000;
const MAX_RBAC_ROLES: usize = 100_000;
const MAX_RBAC_GRANTS: usize = 1_000_000;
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
    Unauthorized,
    InvalidRbacState,
    AuditCorrupt,
    LastAdminRequired,
    BootstrapNotArmed,
    BootstrapAlreadyArmed,
    BootstrapClosed,
    BootstrapExpired,
    InvalidBootstrapChallenge,
    BootstrapAttemptsExceeded,
    InvalidBootstrapPolicy,
    Security(SecurityError),
}

impl From<SecurityError> for SecurityStoreError {
    fn from(value: SecurityError) -> Self {
        Self::Security(value)
    }
}

/// Append-only, hash-chained audit record for a committed RBAC mutation.
/// The chain detects accidental or unauthorized edits to individual records;
/// it is not a substitute for OS-protected storage or an external signed anchor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecurityAuditRecord {
    pub sequence: u64,
    pub rbac_revision: u64,
    pub actor_user_id: String,
    pub action: String,
    pub target: String,
    pub scope: AuthorizationScope,
    pub timestamp_unix: u64,
    pub previous_hash: String,
    pub record_hash: String,
}

/// Audit metadata committed atomically with an RBAC state replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RbacAuditContext {
    pub timestamp_unix: u64,
    pub action: String,
    pub target: String,
}

#[derive(Serialize)]
struct AuditHashPayload<'a> {
    sequence: u64,
    rbac_revision: u64,
    actor_user_id: &'a str,
    action: &'a str,
    target: &'a str,
    scope: &'a AuthorizationScope,
    timestamp_unix: u64,
    previous_hash: &'a str,
}

fn audit_record_hash(record: &SecurityAuditRecord) -> Result<String, SecurityStoreError> {
    let payload = AuditHashPayload {
        sequence: record.sequence,
        rbac_revision: record.rbac_revision,
        actor_user_id: &record.actor_user_id,
        action: &record.action,
        target: &record.target,
        scope: &record.scope,
        timestamp_unix: record.timestamp_unix,
        previous_hash: &record.previous_hash,
    };
    let bytes = serde_json::to_vec(&payload).map_err(|_| SecurityStoreError::AuditCorrupt)?;
    let digest = Sha256::digest(bytes);
    let mut encoded = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        write!(&mut encoded, "{byte:02x}").map_err(|_| SecurityStoreError::AuditCorrupt)?;
    }
    Ok(encoded)
}

fn validate_audit_chain(records: &[SecurityAuditRecord]) -> Result<(), SecurityStoreError> {
    if records.len() > MAX_AUDIT_RECORDS {
        return Err(SecurityStoreError::CapacityExceeded);
    }
    let mut previous = String::new();
    for (index, record) in records.iter().enumerate() {
        if record.sequence != (index as u64).saturating_add(1)
            || record.rbac_revision != record.sequence
            || validate_user_id(&record.actor_user_id).is_err()
            || !valid_audit_text(&record.action, 128)
            || !valid_audit_text(&record.target, 256)
            || !record.scope_is_valid()
            || record.previous_hash != previous
            || record.record_hash != audit_record_hash(record)?
        {
            return Err(SecurityStoreError::AuditCorrupt);
        }
        previous.clone_from(&record.record_hash);
    }
    Ok(())
}

fn valid_audit_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

impl SecurityAuditRecord {
    fn scope_is_valid(&self) -> bool {
        match &self.scope {
            AuthorizationScope::Installation => true,
            AuthorizationScope::Project(id) | AuthorizationScope::Station(id) => {
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RbacSnapshot {
    pub revision: u64,
    pub roles: Vec<RoleDefinition>,
    pub grants: Vec<RoleGrant>,
    pub audit: Vec<SecurityAuditRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BootstrapChallengeRecord {
    schema_version: u16,
    token_digest: TokenHash,
    created_at_unix: u64,
    expires_at_unix: u64,
    max_attempts: u8,
    failed_attempts: u8,
    revision: u64,
    closed: bool,
    consumed_at_unix: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BootstrapStatus {
    pub revision: u64,
    pub armed: bool,
    pub closed: bool,
    pub consumed: bool,
    pub failed_attempts: u8,
    pub max_attempts: u8,
    pub expires_at_unix: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BootstrapAttemptOutcome {
    InvalidChallenge,
    Expired,
    AttemptsExhausted,
    Closed,
    Success,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapAttemptRecord {
    pub sequence: u64,
    pub attempted_at_unix: u64,
    pub outcome: BootstrapAttemptOutcome,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecurityDatabase {
    schema_version: u16,
    users: BTreeMap<String, UserRecord>,
    /// Keyed by lowercase hex SHA-256 digest of the opaque session token.
    sessions: BTreeMap<String, SessionRecord>,
    #[serde(default)]
    rbac_revision: u64,
    #[serde(default)]
    roles: BTreeMap<String, RoleDefinition>,
    #[serde(default)]
    grants: BTreeMap<String, RoleGrant>,
    #[serde(default)]
    audit: Vec<SecurityAuditRecord>,
    #[serde(default)]
    bootstrap_challenge: Option<BootstrapChallengeRecord>,
    #[serde(default)]
    bootstrap_consumed: bool,
    #[serde(default)]
    bootstrap_revision: u64,
    #[serde(default)]
    bootstrap_attempts: Vec<BootstrapAttemptRecord>,
}

impl Default for SecurityDatabase {
    fn default() -> Self {
        Self {
            schema_version: STORE_SCHEMA_VERSION,
            users: BTreeMap::new(),
            sessions: BTreeMap::new(),
            rbac_revision: 0,
            roles: BTreeMap::new(),
            grants: BTreeMap::new(),
            audit: Vec::new(),
            bootstrap_challenge: None,
            bootstrap_consumed: false,
            bootstrap_revision: 0,
            bootstrap_attempts: Vec::new(),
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

    /// Read non-secret bootstrap state for the local setup CLI.
    #[allow(dead_code)] // Reserved for the trusted local setup CLI; not exposed over HTTP.
    pub(crate) fn bootstrap_status(&self) -> Result<BootstrapStatus, SecurityStoreError> {
        self.with_database(false, |database| {
            let challenge = database.bootstrap_challenge.as_ref();
            Ok(BootstrapStatus {
                revision: database.bootstrap_revision,
                armed: challenge.is_some(),
                closed: challenge.is_some_and(|record| record.closed),
                consumed: database.bootstrap_consumed,
                failed_attempts: challenge.map_or(0, |record| record.failed_attempts),
                max_attempts: challenge.map_or(0, |record| record.max_attempts),
                expires_at_unix: challenge.map(|record| record.expires_at_unix),
            })
        })
    }

    /// Provision the first-admin challenge from the trusted local installer.
    /// The challenge token is never persisted; only its domain-separated digest is.
    /// The caller must display the secret once through a protected local channel.
    #[allow(dead_code)] // Called by the pending OS-privileged setup CLI.
    pub(crate) fn provision_bootstrap_challenge(
        &self,
        challenge: &SecretToken,
        now_unix: u64,
        expires_at_unix: u64,
    ) -> Result<u64, SecurityStoreError> {
        if expires_at_unix <= now_unix || expires_at_unix.saturating_sub(now_unix) > 900 {
            return Err(SecurityStoreError::InvalidBootstrapPolicy);
        }
        let digest = hash_bootstrap_challenge_token(challenge.expose())?;
        self.with_database(true, |database| {
            if !database.users.is_empty()
                || database.rbac_revision != 0
                || database.bootstrap_consumed
            {
                return Err(SecurityStoreError::BootstrapClosed);
            }
            if database.bootstrap_challenge.is_some() {
                return Err(SecurityStoreError::BootstrapAlreadyArmed);
            }
            let revision = database
                .bootstrap_revision
                .checked_add(1)
                .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;
            database.bootstrap_challenge = Some(BootstrapChallengeRecord {
                schema_version: 1,
                token_digest: digest,
                created_at_unix: now_unix,
                expires_at_unix,
                max_attempts: 5,
                failed_attempts: 0,
                revision: 1,
                closed: false,
                consumed_at_unix: None,
            });
            database.bootstrap_revision = revision;
            Ok(revision)
        })
    }

    /// Re-issue is deliberately crate-private and must only be called by the
    /// local setup CLI after OS-level privileged confirmation. It is never an
    /// HTTP or Workbench operation. An active challenge cannot be replaced.
    #[allow(dead_code)] // Called by the pending OS-privileged setup CLI.
    pub(crate) fn reissue_bootstrap_challenge(
        &self,
        challenge: &SecretToken,
        expected_bootstrap_revision: u64,
        now_unix: u64,
        expires_at_unix: u64,
    ) -> Result<u64, SecurityStoreError> {
        if expires_at_unix <= now_unix || expires_at_unix.saturating_sub(now_unix) > 900 {
            return Err(SecurityStoreError::InvalidBootstrapPolicy);
        }
        let digest = hash_bootstrap_challenge_token(challenge.expose())?;
        self.with_database(true, |database| {
            if !database.users.is_empty()
                || database.rbac_revision != 0
                || database.bootstrap_consumed
            {
                return Err(SecurityStoreError::BootstrapClosed);
            }
            if database.bootstrap_attempts.len() >= 1_000 {
                return Err(SecurityStoreError::CapacityExceeded);
            }
            if database.bootstrap_revision != expected_bootstrap_revision {
                return Err(SecurityStoreError::RevisionConflict);
            }
            let current = database
                .bootstrap_challenge
                .as_ref()
                .ok_or(SecurityStoreError::BootstrapNotArmed)?;
            if now_unix < current.created_at_unix {
                return Err(SecurityStoreError::InvalidBootstrapPolicy);
            }
            if !current.closed && now_unix < current.expires_at_unix {
                return Err(SecurityStoreError::BootstrapAlreadyArmed);
            }
            let challenge_revision = current
                .revision
                .checked_add(1)
                .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;
            let revision = database
                .bootstrap_revision
                .checked_add(1)
                .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;
            database.bootstrap_challenge = Some(BootstrapChallengeRecord {
                schema_version: 1,
                token_digest: digest,
                created_at_unix: now_unix,
                expires_at_unix,
                max_attempts: 5,
                failed_attempts: 0,
                revision: challenge_revision,
                closed: false,
                consumed_at_unix: None,
            });
            database.bootstrap_revision = revision;
            Ok(revision)
        })
    }

    /// Atomically consumes the challenge, creates the first user, installs the
    /// canonical installation-scoped system.admin grant, and appends the
    /// bootstrap audit record. Wrong/expired attempts are persisted before the
    /// error is returned so attempt limits survive process restarts.
    #[allow(dead_code)] // Called by the pending OS-privileged setup CLI.
    pub(crate) fn bootstrap_first_admin(
        &self,
        challenge_token: &str,
        user: UserRecord,
        now_unix: u64,
    ) -> Result<(), SecurityStoreError> {
        validate_user(&user)?;
        if !user.enabled
            || user.failed_login_count != 0
            || user.locked_until_unix.is_some()
            || user.created_at_unix > now_unix
        {
            return Err(SecurityStoreError::InvalidUserRecord);
        }
        let result = self.with_database(true, |database| {
            if database.bootstrap_consumed {
                let challenge = database
                    .bootstrap_challenge
                    .as_mut()
                    .ok_or(SecurityStoreError::BootstrapClosed)?;
                challenge.revision = challenge
                    .revision
                    .checked_add(1)
                    .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;
                append_bootstrap_attempt(database, now_unix, BootstrapAttemptOutcome::Closed)?;
                return Ok(Err(SecurityStoreError::BootstrapClosed));
            }
            if !database.users.is_empty() || database.rbac_revision != 0 {
                return Err(SecurityStoreError::BootstrapClosed);
            }
            let challenge = database
                .bootstrap_challenge
                .as_ref()
                .ok_or(SecurityStoreError::BootstrapNotArmed)?;
            if challenge.closed {
                let exhausted = challenge.failed_attempts >= challenge.max_attempts;
                let challenge = database
                    .bootstrap_challenge
                    .as_mut()
                    .ok_or(SecurityStoreError::BootstrapNotArmed)?;
                challenge.revision = challenge
                    .revision
                    .checked_add(1)
                    .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;
                let outcome = if exhausted {
                    BootstrapAttemptOutcome::AttemptsExhausted
                } else {
                    BootstrapAttemptOutcome::Closed
                };
                append_bootstrap_attempt(database, now_unix, outcome)?;
                let error = if exhausted {
                    SecurityStoreError::BootstrapAttemptsExceeded
                } else {
                    SecurityStoreError::BootstrapClosed
                };
                return Ok(Err(error));
            }
            if now_unix < challenge.created_at_unix || now_unix >= challenge.expires_at_unix {
                let challenge = database
                    .bootstrap_challenge
                    .as_mut()
                    .ok_or(SecurityStoreError::BootstrapNotArmed)?;
                challenge.closed = true;
                challenge.revision = challenge
                    .revision
                    .checked_add(1)
                    .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;
                append_bootstrap_attempt(database, now_unix, BootstrapAttemptOutcome::Expired)?;
                return Ok(Err(SecurityStoreError::BootstrapExpired));
            }
            if challenge.failed_attempts >= challenge.max_attempts {
                let challenge = database
                    .bootstrap_challenge
                    .as_mut()
                    .ok_or(SecurityStoreError::BootstrapNotArmed)?;
                challenge.closed = true;
                append_bootstrap_attempt(
                    database,
                    now_unix,
                    BootstrapAttemptOutcome::AttemptsExhausted,
                )?;
                return Ok(Err(SecurityStoreError::BootstrapAttemptsExceeded));
            }
            let challenge_matches = challenge
                .token_digest
                .matches_bootstrap_challenge(challenge_token);
            if !challenge_matches {
                let challenge = database
                    .bootstrap_challenge
                    .as_mut()
                    .ok_or(SecurityStoreError::BootstrapNotArmed)?;
                challenge.failed_attempts = challenge.failed_attempts.saturating_add(1);
                challenge.revision = challenge
                    .revision
                    .checked_add(1)
                    .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;
                let exhausted = challenge.failed_attempts >= challenge.max_attempts;
                if exhausted {
                    challenge.closed = true;
                }
                let outcome = if exhausted {
                    BootstrapAttemptOutcome::AttemptsExhausted
                } else {
                    BootstrapAttemptOutcome::InvalidChallenge
                };
                append_bootstrap_attempt(database, now_unix, outcome)?;
                let error = if exhausted {
                    SecurityStoreError::BootstrapAttemptsExceeded
                } else {
                    SecurityStoreError::InvalidBootstrapChallenge
                };
                return Ok(Err(error));
            }

            if database.users.contains_key(&user.user_id)
                || database
                    .users
                    .values()
                    .any(|existing| existing.username == user.username)
            {
                return Err(SecurityStoreError::InvalidRbacState);
            }
            let admin_role_id =
                RoleId::new("system-admin").map_err(|_| SecurityStoreError::InvalidRbacState)?;
            let admin_role = RoleDefinition::new(
                admin_role_id.clone(),
                "System Administrator",
                1,
                [
                    PermissionId::system_admin(),
                    PermissionId::new("security", "rbac", "write", 1)
                        .map_err(|_| SecurityStoreError::InvalidRbacState)?,
                ]
                .into_iter()
                .collect(),
            )
            .map_err(|_| SecurityStoreError::InvalidRbacState)?;
            let admin_grant = RoleGrant {
                grant_id: "bootstrap-admin".into(),
                user_id: user.user_id.clone(),
                role_id: admin_role_id.clone(),
                scope: AuthorizationScope::Installation,
                revision: 1,
                granted_by: user.user_id.clone(),
                granted_at_unix: now_unix,
            };
            admin_grant
                .validate()
                .map_err(|_| SecurityStoreError::InvalidRbacState)?;

            let challenge = database
                .bootstrap_challenge
                .as_mut()
                .ok_or(SecurityStoreError::BootstrapNotArmed)?;
            challenge.closed = true;
            challenge.consumed_at_unix = Some(now_unix);
            challenge.revision = challenge
                .revision
                .checked_add(1)
                .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;

            database.users.insert(user.user_id.clone(), user.clone());
            database
                .roles
                .insert(admin_role.role_id.as_str().into(), admin_role);
            database
                .grants
                .insert(admin_grant.grant_id.clone(), admin_grant);
            database.rbac_revision = 1;
            let mut audit = SecurityAuditRecord {
                sequence: 1,
                rbac_revision: 1,
                actor_user_id: user.user_id.clone(),
                action: "bootstrap.first_admin".into(),
                target: "installation".into(),
                scope: AuthorizationScope::Installation,
                timestamp_unix: now_unix,
                previous_hash: String::new(),
                record_hash: String::new(),
            };
            audit.record_hash = audit_record_hash(&audit)?;
            database.audit.push(audit);
            database.bootstrap_consumed = true;
            append_bootstrap_attempt(database, now_unix, BootstrapAttemptOutcome::Success)?;
            Ok(Ok(()))
        })?;
        result
    }

    #[allow(dead_code)] // Reserved for the trusted Rust user-management service.
    pub(crate) fn create_user(&self, user: UserRecord) -> Result<(), SecurityStoreError> {
        validate_user(&user)?;
        self.with_database(true, |database| {
            if database.bootstrap_challenge.is_some() && !database.bootstrap_consumed {
                return Err(SecurityStoreError::BootstrapClosed);
            }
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

    #[allow(dead_code)] // Reserved for the trusted Rust user-management service.
    pub(crate) fn user_by_id(&self, user_id: &str) -> Result<UserRecord, SecurityStoreError> {
        self.with_database(false, |database| {
            database
                .users
                .get(user_id)
                .cloned()
                .ok_or(SecurityStoreError::UserNotFound)
        })
    }

    pub(crate) fn user_by_username(
        &self,
        username: &str,
    ) -> Result<UserRecord, SecurityStoreError> {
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
    #[allow(dead_code)] // Reserved for the trusted Rust user-management service.
    pub(crate) fn replace_user(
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
            let mut proposed_users = database.users.clone();
            proposed_users.insert(proposed.user_id.clone(), proposed.clone());
            if database.rbac_revision > 0
                && !has_enabled_installation_admin(
                    &proposed_users,
                    &database.roles,
                    &database.grants,
                )
            {
                return Err(SecurityStoreError::LastAdminRequired);
            }
            database
                .users
                .insert(proposed.user_id.clone(), proposed.clone());
            Ok(proposed)
        })
    }

    /// Atomically records a failed credential check and applies account lockout.
    /// The caller must perform a password hash verification before invoking this.
    pub(crate) fn record_failed_login(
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
    pub(crate) fn clear_failed_login_state(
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

    pub(crate) fn create_session(&self, session: SessionRecord) -> Result<(), SecurityStoreError> {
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

    #[allow(dead_code)] // Reserved for the trusted Rust session authentication service.
    pub(crate) fn session_by_token(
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
    #[allow(dead_code)] // Reserved for the trusted Rust session authentication service.
    pub(crate) fn touch_session(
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

    #[allow(dead_code)] // Reserved for the trusted Rust session lifecycle service.
    pub(crate) fn revoke_session(
        &self,
        token: &str,
        now_unix: u64,
    ) -> Result<(), SecurityStoreError> {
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

    #[allow(dead_code)] // Reserved for the trusted Rust session lifecycle service.
    pub(crate) fn revoke_all_user_sessions(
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

    #[allow(dead_code)] // Reserved for the trusted Rust session-reaper service.
    pub(crate) fn purge_inactive_sessions(
        &self,
        now_unix: u64,
    ) -> Result<usize, SecurityStoreError> {
        self.with_database(true, |database| {
            let before = database.sessions.len();
            database.sessions.retain(|_, session| {
                matches!(session.validity_at(now_unix), Ok(SessionValidity::Active))
            });
            Ok(before - database.sessions.len())
        })
    }

    /// Read the current RBAC state and its audit trail as one consistent snapshot.
    #[allow(dead_code)] // Reserved for the trusted Rust authorization adapter.
    pub(crate) fn rbac_snapshot(&self) -> Result<RbacSnapshot, SecurityStoreError> {
        self.with_database(false, |database| {
            Ok(RbacSnapshot {
                revision: database.rbac_revision,
                roles: database.roles.values().cloned().collect(),
                grants: database.grants.values().cloned().collect(),
                audit: database.audit.clone(),
            })
        })
    }

    /// Replace the complete RBAC definition under one cross-process lock and one
    /// atomic file replacement. The caller must already hold the exact
    /// security.rbac.write permission at the requested scope. The matching
    /// audit record is appended in the same durable transaction; if validation,
    /// audit construction, serialization or persistence fails, neither change
    /// becomes visible.
    #[allow(dead_code)] // Reserved for the trusted Rust authorization adapter.
    pub(crate) fn replace_rbac_state_authorized(
        &self,
        principal: &AuthenticatedPrincipal,
        scope: AuthorizationScope,
        proposed_roles: Vec<RoleDefinition>,
        proposed_grants: Vec<RoleGrant>,
        expected_revision: u64,
        audit_context: RbacAuditContext,
    ) -> Result<u64, SecurityStoreError> {
        if !valid_audit_text(&audit_context.action, 128)
            || !valid_audit_text(&audit_context.target, 256)
        {
            return Err(SecurityStoreError::InvalidRbacState);
        }
        let permission = PermissionId::new("security", "rbac", "write", 1)
            .map_err(|_| SecurityStoreError::InvalidRbacState)?;
        self.with_database(true, |database| {
            if database.rbac_revision != expected_revision {
                return Err(SecurityStoreError::RevisionConflict);
            }
            let actor = database
                .users
                .get(principal.user_id())
                .ok_or(SecurityStoreError::Unauthorized)?;
            if !actor.enabled || actor.auth_epoch != principal.user_auth_epoch() {
                return Err(SecurityStoreError::Unauthorized);
            }
            let current_roles: Vec<_> = database.roles.values().cloned().collect();
            let current_grants: Vec<_> = database.grants.values().cloned().collect();
            if authorize(
                principal,
                &permission,
                &scope,
                &current_roles,
                &current_grants,
            ) != AuthorizationDecision::Allow
            {
                return Err(SecurityStoreError::Unauthorized);
            }

            let mut next_roles = BTreeMap::new();
            for role in proposed_roles {
                if RoleId::new(role.role_id.as_str()).is_err()
                    || role.revision == 0
                    || role.display_name.trim().is_empty()
                    || role.display_name.len() > 128
                    || role.permissions.iter().any(|permission| {
                        PermissionId::new(
                            permission_namespace(permission),
                            permission_resource(permission),
                            permission_action(permission),
                            permission.version(),
                        )
                        .is_err()
                    })
                {
                    return Err(SecurityStoreError::InvalidRbacState);
                }
                let key = role.role_id.as_str().to_owned();
                if next_roles.insert(key, role).is_some() {
                    return Err(SecurityStoreError::InvalidRbacState);
                }
            }
            if next_roles.len() > MAX_RBAC_ROLES {
                return Err(SecurityStoreError::CapacityExceeded);
            }

            let mut next_grants = BTreeMap::new();
            for grant in proposed_grants {
                grant
                    .validate()
                    .map_err(|_| SecurityStoreError::InvalidRbacState)?;
                let is_new_or_changed = database
                    .grants
                    .get(&grant.grant_id)
                    .is_none_or(|current| current != &grant);
                if !database.users.contains_key(&grant.user_id)
                    || (is_new_or_changed && grant.granted_by != principal.user_id())
                    || !database.users.contains_key(&grant.granted_by)
                    || !next_roles.contains_key(grant.role_id.as_str())
                {
                    return Err(SecurityStoreError::InvalidRbacState);
                }
                let role = next_roles
                    .get(grant.role_id.as_str())
                    .ok_or(SecurityStoreError::InvalidRbacState)?;
                let declares_admin = role
                    .permissions
                    .iter()
                    .any(|permission| permission.as_stable_key() == "system.admin.all@v1");
                if declares_admin && grant.scope != AuthorizationScope::Installation {
                    return Err(SecurityStoreError::InvalidRbacState);
                }
                let key = grant.grant_id.clone();
                if next_grants.insert(key, grant).is_some() {
                    return Err(SecurityStoreError::InvalidRbacState);
                }
            }
            if next_grants.len() > MAX_RBAC_GRANTS {
                return Err(SecurityStoreError::CapacityExceeded);
            }

            // A project/station grant cannot be used as a confused deputy to
            // rewrite global role definitions or grants in another scope.
            if scope != AuthorizationScope::Installation {
                if next_roles != database.roles {
                    return Err(SecurityStoreError::Unauthorized);
                }
                for (id, current) in &database.grants {
                    if next_grants.get(id) != Some(current) && current.scope != scope {
                        return Err(SecurityStoreError::Unauthorized);
                    }
                }
                for (id, proposed) in &next_grants {
                    if database.grants.get(id) != Some(proposed) && proposed.scope != scope {
                        return Err(SecurityStoreError::Unauthorized);
                    }
                }
            }

            // Per-object revisions remain monotonic in addition to the
            // aggregate RBAC CAS revision.
            for (id, proposed) in &next_roles {
                match database.roles.get(id) {
                    Some(current) if current == proposed => {}
                    Some(current) if proposed.revision == current.revision.saturating_add(1) => {}
                    None if proposed.revision == 1 => {}
                    _ => return Err(SecurityStoreError::RevisionConflict),
                }
            }
            for (id, proposed) in &next_grants {
                match database.grants.get(id) {
                    Some(current) if current == proposed => {}
                    Some(current) if proposed.revision == current.revision.saturating_add(1) => {}
                    None if proposed.revision == 1 => {}
                    _ => return Err(SecurityStoreError::RevisionConflict),
                }
            }

            if !has_enabled_installation_admin(&database.users, &next_roles, &next_grants) {
                return Err(SecurityStoreError::LastAdminRequired);
            }

            let next_revision = database
                .rbac_revision
                .checked_add(1)
                .ok_or(SecurityStoreError::InvalidRbacState)?;
            let previous_hash = database
                .audit
                .last()
                .map(|record| record.record_hash.clone())
                .unwrap_or_default();
            if database.audit.len() >= MAX_AUDIT_RECORDS {
                return Err(SecurityStoreError::CapacityExceeded);
            }
            let mut audit = SecurityAuditRecord {
                sequence: (database.audit.len() as u64).saturating_add(1),
                rbac_revision: next_revision,
                actor_user_id: principal.user_id().to_owned(),
                action: audit_context.action,
                target: audit_context.target,
                scope,
                timestamp_unix: audit_context.timestamp_unix,
                previous_hash,
                record_hash: String::new(),
            };
            audit.record_hash = audit_record_hash(&audit)?;
            database.roles = next_roles;
            database.grants = next_grants;
            database.rbac_revision = next_revision;
            database.audit.push(audit);
            Ok(next_revision)
        })
    }
}

#[allow(dead_code)] // Used by the pending trusted local bootstrap adapter.
fn append_bootstrap_attempt(
    database: &mut SecurityDatabase,
    attempted_at_unix: u64,
    outcome: BootstrapAttemptOutcome,
) -> Result<(), SecurityStoreError> {
    if database.bootstrap_attempts.len() >= 1_000 {
        return Err(SecurityStoreError::CapacityExceeded);
    }
    let sequence = (database.bootstrap_attempts.len() as u64)
        .checked_add(1)
        .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;
    database.bootstrap_revision = database
        .bootstrap_revision
        .checked_add(1)
        .ok_or(SecurityStoreError::InvalidBootstrapPolicy)?;
    database.bootstrap_attempts.push(BootstrapAttemptRecord {
        sequence,
        attempted_at_unix,
        outcome,
    });
    Ok(())
}

fn has_enabled_installation_admin(
    users: &BTreeMap<String, UserRecord>,
    roles: &BTreeMap<String, RoleDefinition>,
    grants: &BTreeMap<String, RoleGrant>,
) -> bool {
    grants.values().any(|grant| {
        if grant.scope != AuthorizationScope::Installation
            || !users.get(&grant.user_id).is_some_and(|user| user.enabled)
        {
            return false;
        }
        roles.get(grant.role_id.as_str()).is_some_and(|role| {
            role.permissions
                .iter()
                .any(|permission| permission.as_stable_key() == "system.admin.all@v1")
        })
    })
}

fn permission_namespace(permission: &PermissionId) -> &str {
    // Stable-key parsing is intentionally avoided; accessors below expose the
    // validated typed components to this module.
    permission.namespace()
}
fn permission_resource(permission: &PermissionId) -> &str {
    permission.resource()
}
fn permission_action(permission: &PermissionId) -> &str {
    permission.action()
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
    if database.users.len() > MAX_USERS
        || database.sessions.len() > MAX_SESSIONS
        || database.roles.len() > MAX_RBAC_ROLES
        || database.grants.len() > MAX_RBAC_GRANTS
    {
        return Err(SecurityStoreError::CapacityExceeded);
    }
    if (database.rbac_revision == 0
        && (!database.roles.is_empty()
            || !database.grants.is_empty()
            || !database.audit.is_empty()))
        || database.rbac_revision as usize != database.audit.len()
    {
        return Err(SecurityStoreError::CorruptStore);
    }
    validate_audit_chain(&database.audit)?;
    if database.bootstrap_attempts.len() > 1_000
        || database
            .bootstrap_attempts
            .iter()
            .enumerate()
            .any(|(index, attempt)| attempt.sequence != (index as u64).saturating_add(1))
    {
        return Err(SecurityStoreError::CorruptStore);
    }
    if let Some(challenge) = &database.bootstrap_challenge {
        if challenge.schema_version != 1
            || challenge.created_at_unix >= challenge.expires_at_unix
            || challenge.max_attempts != 5
            || challenge.failed_attempts > challenge.max_attempts
            || challenge.revision == 0
            || challenge.revision != database.bootstrap_revision
            || challenge.consumed_at_unix.is_some() != database.bootstrap_consumed
            || (database.bootstrap_consumed && !challenge.closed)
            || challenge.consumed_at_unix.is_some_and(|consumed| {
                consumed < challenge.created_at_unix || consumed >= challenge.expires_at_unix
            })
            || (challenge.failed_attempts >= challenge.max_attempts && !challenge.closed)
        {
            return Err(SecurityStoreError::CorruptStore);
        }
    } else if database.bootstrap_consumed || database.bootstrap_revision != 0 {
        return Err(SecurityStoreError::CorruptStore);
    }
    let bootstrap_success_count = database
        .bootstrap_attempts
        .iter()
        .filter(|attempt| attempt.outcome == BootstrapAttemptOutcome::Success)
        .count();
    if (database.bootstrap_consumed && bootstrap_success_count != 1)
        || (!database.bootstrap_consumed && bootstrap_success_count != 0)
    {
        return Err(SecurityStoreError::CorruptStore);
    }
    if database.bootstrap_consumed
        && (database.users.is_empty()
            || database.rbac_revision == 0
            || !has_enabled_installation_admin(&database.users, &database.roles, &database.grants))
    {
        return Err(SecurityStoreError::CorruptStore);
    }
    if database.rbac_revision > 0
        && !has_enabled_installation_admin(&database.users, &database.roles, &database.grants)
    {
        return Err(SecurityStoreError::CorruptStore);
    }
    if database
        .audit
        .iter()
        .any(|record| !database.users.contains_key(&record.actor_user_id))
    {
        return Err(SecurityStoreError::CorruptStore);
    }
    for (key, role) in &database.roles {
        if key != role.role_id.as_str()
            || RoleId::new(role.role_id.as_str()).is_err()
            || role.revision == 0
            || role.display_name.trim().is_empty()
            || role.display_name.len() > 128
            || role.permissions.iter().any(|permission| {
                PermissionId::new(
                    permission_namespace(permission),
                    permission_resource(permission),
                    permission_action(permission),
                    permission.version(),
                )
                .is_err()
            })
        {
            return Err(SecurityStoreError::CorruptStore);
        }
    }
    for (key, grant) in &database.grants {
        grant
            .validate()
            .map_err(|_| SecurityStoreError::CorruptStore)?;
        if key != &grant.grant_id
            || !database.users.contains_key(&grant.user_id)
            || !database.users.contains_key(&grant.granted_by)
            || !database.roles.contains_key(grant.role_id.as_str())
        {
            return Err(SecurityStoreError::CorruptStore);
        }
        let role = database
            .roles
            .get(grant.role_id.as_str())
            .ok_or(SecurityStoreError::CorruptStore)?;
        if role
            .permissions
            .iter()
            .any(|permission| permission.as_stable_key() == "system.admin.all@v1")
            && grant.scope != AuthorizationScope::Installation
        {
            return Err(SecurityStoreError::CorruptStore);
        }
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
    use crate::{hash_password, issue_bootstrap_challenge_token, issue_session_tokens};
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

    fn rbac_write_permission() -> PermissionId {
        PermissionId::new("security", "rbac", "write", 1).unwrap()
    }

    fn seeded_admin_role() -> RoleDefinition {
        RoleDefinition::new(
            RoleId::new("security-admin").unwrap(),
            "Security administrator",
            1,
            [rbac_write_permission(), PermissionId::system_admin()]
                .into_iter()
                .collect(),
        )
        .unwrap()
    }

    fn seeded_admin_grant() -> RoleGrant {
        RoleGrant {
            grant_id: "grant-admin".into(),
            user_id: "user-01".into(),
            role_id: RoleId::new("security-admin").unwrap(),
            scope: AuthorizationScope::Installation,
            revision: 1,
            granted_by: "user-01".into(),
            granted_at_unix: 100,
        }
    }

    fn seed_admin_authority(store: &UserSessionStore) {
        store
            .with_database(true, |database| {
                let role = seeded_admin_role();
                let grant = seeded_admin_grant();
                database.roles.insert(role.role_id.as_str().into(), role);
                database.grants.insert(grant.grant_id.clone(), grant);
                database.rbac_revision = 1;
                let mut audit = SecurityAuditRecord {
                    sequence: 1,
                    rbac_revision: 1,
                    actor_user_id: "user-01".into(),
                    action: "bootstrap.complete".into(),
                    target: "installation".into(),
                    scope: AuthorizationScope::Installation,
                    timestamp_unix: 100,
                    previous_hash: String::new(),
                    record_hash: String::new(),
                };
                audit.record_hash = audit_record_hash(&audit)?;
                database.audit.push(audit);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn rbac_roles_grants_and_audit_commit_as_one_durable_revision() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        store
            .create_user(
                UserRecord::new(
                    "user-02",
                    "operator@avic",
                    hash_password("another correct horse battery staple").unwrap(),
                    100,
                )
                .unwrap(),
            )
            .unwrap();
        seed_admin_authority(&store);

        let principal =
            AuthenticatedPrincipal::from_authenticated_user("user-01".into(), 1).unwrap();
        let admin_role = seeded_admin_role();
        let viewer_role = RoleDefinition::new(
            RoleId::new("station-viewer").unwrap(),
            "Station viewer",
            1,
            [PermissionId::new("engineering", "tree", "read", 1).unwrap()]
                .into_iter()
                .collect(),
        )
        .unwrap();
        let admin_grant = seeded_admin_grant();
        let viewer_grant = RoleGrant {
            grant_id: "grant-viewer".into(),
            user_id: "user-02".into(),
            role_id: RoleId::new("station-viewer").unwrap(),
            scope: AuthorizationScope::station("station-01").unwrap(),
            revision: 1,
            granted_by: "user-01".into(),
            granted_at_unix: 200,
        };

        assert_eq!(
            store.replace_rbac_state_authorized(
                &principal,
                AuthorizationScope::Installation,
                vec![admin_role, viewer_role],
                vec![admin_grant, viewer_grant],
                1,
                RbacAuditContext {
                    timestamp_unix: 200,
                    action: "role.assign".into(),
                    target: "user-02".into()
                },
            ),
            Ok(2)
        );

        let snapshot = store.rbac_snapshot().unwrap();
        assert_eq!(snapshot.revision, 2);
        assert_eq!(snapshot.roles.len(), 2);
        assert_eq!(snapshot.grants.len(), 2);
        assert_eq!(snapshot.audit.len(), 2);
        assert_eq!(snapshot.audit[1].sequence, 2);
        assert_eq!(
            snapshot.audit[1].previous_hash,
            snapshot.audit[0].record_hash
        );

        drop(store);
        let reopened = UserSessionStore::open(root.path()).unwrap();
        let durable = reopened.rbac_snapshot().unwrap();
        assert_eq!(durable.revision, 2);
        assert_eq!(durable.audit[1].action, "role.assign");
    }

    #[test]
    fn stale_authenticated_principal_epoch_cannot_mutate_rbac() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        seed_admin_authority(&store);
        let stale = AuthenticatedPrincipal::from_authenticated_user("user-01".into(), 2).unwrap();

        assert_eq!(
            store.replace_rbac_state_authorized(
                &stale,
                AuthorizationScope::Installation,
                vec![seeded_admin_role()],
                vec![seeded_admin_grant()],
                1,
                RbacAuditContext {
                    timestamp_unix: 200,
                    action: "role.update".into(),
                    target: "security-admin".into()
                },
            ),
            Err(SecurityStoreError::Unauthorized)
        );
        let snapshot = store.rbac_snapshot().unwrap();
        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.audit.len(), 1);
    }

    #[test]
    fn unauthorized_rbac_mutation_writes_neither_state_nor_audit() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        let principal =
            AuthenticatedPrincipal::from_authenticated_user("user-01".into(), 1).unwrap();

        assert_eq!(
            store.replace_rbac_state_authorized(
                &principal,
                AuthorizationScope::Installation,
                Vec::new(),
                Vec::new(),
                0,
                RbacAuditContext {
                    timestamp_unix: 200,
                    action: "role.assign".into(),
                    target: "user-02".into()
                },
            ),
            Err(SecurityStoreError::Unauthorized)
        );
        let snapshot = store.rbac_snapshot().unwrap();
        assert_eq!(snapshot.revision, 0);
        assert!(snapshot.roles.is_empty());
        assert!(snapshot.grants.is_empty());
        assert!(snapshot.audit.is_empty());
    }

    #[test]
    fn project_scoped_rbac_writer_cannot_change_another_scope_or_global_roles() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        store
            .create_user(
                UserRecord::new(
                    "user-02",
                    "operator@avic",
                    hash_password("another correct horse battery staple").unwrap(),
                    100,
                )
                .unwrap(),
            )
            .unwrap();
        seed_admin_authority(&store);
        let principal =
            AuthenticatedPrincipal::from_authenticated_user("user-01".into(), 1).unwrap();
        let mut viewer_roles = vec![seeded_admin_role()];
        viewer_roles.push(
            RoleDefinition::new(
                RoleId::new("station-viewer").unwrap(),
                "Station viewer",
                1,
                [PermissionId::new("engineering", "tree", "read", 1).unwrap()]
                    .into_iter()
                    .collect(),
            )
            .unwrap(),
        );
        let grants = vec![
            seeded_admin_grant(),
            RoleGrant {
                grant_id: "grant-other-project".into(),
                user_id: "user-02".into(),
                role_id: RoleId::new("station-viewer").unwrap(),
                scope: AuthorizationScope::project("project-b").unwrap(),
                revision: 1,
                granted_by: "user-01".into(),
                granted_at_unix: 200,
            },
        ];

        assert_eq!(
            store.replace_rbac_state_authorized(
                &principal,
                AuthorizationScope::project("project-a").unwrap(),
                viewer_roles,
                grants,
                1,
                RbacAuditContext {
                    timestamp_unix: 200,
                    action: "role.assign".into(),
                    target: "project-b".into()
                },
            ),
            Err(SecurityStoreError::Unauthorized)
        );
        let snapshot = store.rbac_snapshot().unwrap();
        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.roles.len(), 1);
        assert_eq!(snapshot.grants.len(), 1);
        assert_eq!(snapshot.audit.len(), 1);
    }

    #[test]
    fn project_scoped_writer_cannot_add_grant_to_another_project() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        store
            .create_user(
                UserRecord::new(
                    "user-02",
                    "operator@avic",
                    hash_password("another correct horse battery staple").unwrap(),
                    100,
                )
                .unwrap(),
            )
            .unwrap();
        seed_admin_authority(&store);

        let project_role = RoleDefinition::new(
            RoleId::new("project-reader").unwrap(),
            "Project reader",
            1,
            [PermissionId::new("engineering", "tree", "read", 1).unwrap()]
                .into_iter()
                .collect(),
        )
        .unwrap();
        let existing_project_grant = RoleGrant {
            grant_id: "grant-project-b".into(),
            user_id: "user-02".into(),
            role_id: RoleId::new("project-reader").unwrap(),
            scope: AuthorizationScope::project("project-b").unwrap(),
            revision: 1,
            granted_by: "user-01".into(),
            granted_at_unix: 150,
        };
        store
            .with_database(true, |database| {
                database
                    .roles
                    .insert(project_role.role_id.as_str().into(), project_role.clone());
                database.grants.insert(
                    existing_project_grant.grant_id.clone(),
                    existing_project_grant.clone(),
                );
                Ok(())
            })
            .unwrap();

        let principal =
            AuthenticatedPrincipal::from_authenticated_user("user-01".into(), 1).unwrap();
        let admin_role = seeded_admin_role();
        let new_project_grant = RoleGrant {
            grant_id: "grant-project-b-2".into(),
            user_id: "user-02".into(),
            role_id: RoleId::new("project-reader").unwrap(),
            scope: AuthorizationScope::project("project-b").unwrap(),
            revision: 1,
            granted_by: "user-01".into(),
            granted_at_unix: 200,
        };
        assert_eq!(
            store.replace_rbac_state_authorized(
                &principal,
                AuthorizationScope::project("project-a").unwrap(),
                vec![admin_role, project_role],
                vec![
                    seeded_admin_grant(),
                    existing_project_grant,
                    new_project_grant
                ],
                1,
                RbacAuditContext {
                    timestamp_unix: 200,
                    action: "role.assign".into(),
                    target: "project-b".into()
                },
            ),
            Err(SecurityStoreError::Unauthorized)
        );
        let snapshot = store.rbac_snapshot().unwrap();
        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.grants.len(), 2);
        assert_eq!(snapshot.audit.len(), 1);
    }

    #[test]
    fn rbac_mutation_cannot_remove_the_last_enabled_installation_admin() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        seed_admin_authority(&store);
        let principal =
            AuthenticatedPrincipal::from_authenticated_user("user-01".into(), 1).unwrap();

        assert_eq!(
            store.replace_rbac_state_authorized(
                &principal,
                AuthorizationScope::Installation,
                Vec::new(),
                Vec::new(),
                1,
                RbacAuditContext {
                    timestamp_unix: 200,
                    action: "role.revoke".into(),
                    target: "last-admin".into()
                },
            ),
            Err(SecurityStoreError::LastAdminRequired)
        );
        let snapshot = store.rbac_snapshot().unwrap();
        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.grants.len(), 1);
        assert_eq!(snapshot.audit.len(), 1);
    }

    #[test]
    fn last_installation_admin_cannot_be_disabled() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        seed_admin_authority(&store);
        let mut proposed = store.user_by_id("user-01").unwrap();
        proposed.enabled = false;
        proposed.revision = 2;
        proposed.auth_epoch = 2;
        proposed.updated_at_unix = 200;

        assert_eq!(
            store.replace_user(proposed, 1),
            Err(SecurityStoreError::LastAdminRequired)
        );
        assert!(store.user_by_id("user-01").unwrap().enabled);
    }

    #[test]
    fn rbac_revision_conflict_does_not_append_audit_record() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        seed_admin_authority(&store);
        let principal =
            AuthenticatedPrincipal::from_authenticated_user("user-01".into(), 1).unwrap();

        assert_eq!(
            store.replace_rbac_state_authorized(
                &principal,
                AuthorizationScope::Installation,
                vec![seeded_admin_role()],
                vec![seeded_admin_grant()],
                0,
                RbacAuditContext {
                    timestamp_unix: 200,
                    action: "role.update".into(),
                    target: "security-admin".into()
                },
            ),
            Err(SecurityStoreError::RevisionConflict)
        );
        let snapshot = store.rbac_snapshot().unwrap();
        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.audit.len(), 1);
    }

    #[test]
    fn audit_hash_chain_detects_modified_persisted_record() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        store.create_user(user()).unwrap();
        seed_admin_authority(&store);
        let path = store.database_path();
        let raw = fs::read_to_string(&path).unwrap();
        let tampered = raw.replace("bootstrap.complete", "bootstrap.tampered");
        fs::write(path, tampered).unwrap();

        let reopened = UserSessionStore::open(root.path()).unwrap();
        assert_eq!(
            reopened.rbac_snapshot(),
            Err(SecurityStoreError::AuditCorrupt)
        );
    }

    fn first_admin_user() -> UserRecord {
        UserRecord::new(
            "admin-01",
            "admin@avic",
            hash_password("first admin secure password phrase").unwrap(),
            100,
        )
        .unwrap()
    }

    #[test]
    fn bootstrap_creates_user_admin_grant_and_consumes_challenge_atomically() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        let challenge = issue_bootstrap_challenge_token().unwrap();
        let challenge_secret = challenge.expose().to_owned();
        store
            .provision_bootstrap_challenge(&challenge, 100, 400)
            .unwrap();

        store
            .bootstrap_first_admin(&challenge_secret, first_admin_user(), 200)
            .unwrap();

        let loaded = store.user_by_id("admin-01").unwrap();
        assert!(loaded.enabled);
        let snapshot = store.rbac_snapshot().unwrap();
        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.roles.len(), 1);
        assert_eq!(snapshot.grants.len(), 1);
        assert_eq!(snapshot.grants[0].scope, AuthorizationScope::Installation);
        assert_eq!(snapshot.grants[0].user_id, "admin-01");
        assert!(snapshot.roles[0]
            .permissions
            .contains(&PermissionId::system_admin()));
        assert_eq!(snapshot.audit.len(), 1);
        assert_eq!(snapshot.audit[0].action, "bootstrap.first_admin");

        let path = store.database_path();
        let bytes = fs::read_to_string(path).unwrap();
        assert!(!bytes.contains(&challenge_secret));
        assert!(!bytes.contains("first admin secure password phrase"));
        assert!(bytes.contains("token_digest"));

        assert_eq!(
            store.bootstrap_first_admin(&challenge_secret, first_admin_user(), 201),
            Err(SecurityStoreError::BootstrapClosed)
        );
        let attempts = store
            .with_database(false, |database| Ok(database.bootstrap_attempts.clone()))
            .unwrap();
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[1].outcome, BootstrapAttemptOutcome::Closed);
    }

    #[test]
    fn bootstrap_wrong_challenge_attempts_persist_and_close_after_five() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        let challenge = issue_bootstrap_challenge_token().unwrap();
        store
            .provision_bootstrap_challenge(&challenge, 100, 400)
            .unwrap();

        for attempt in 0..4 {
            assert_eq!(
                store.bootstrap_first_admin("wrong-secret", first_admin_user(), 110 + attempt),
                Err(SecurityStoreError::InvalidBootstrapChallenge)
            );
        }
        assert_eq!(
            store.bootstrap_first_admin("wrong-secret", first_admin_user(), 115),
            Err(SecurityStoreError::BootstrapAttemptsExceeded)
        );
        drop(store);

        let reopened = UserSessionStore::open(root.path()).unwrap();
        let attempts = reopened
            .with_database(false, |database| Ok(database.bootstrap_attempts.clone()))
            .unwrap();
        assert_eq!(attempts.len(), 5);
        assert_eq!(
            attempts[4].outcome,
            BootstrapAttemptOutcome::AttemptsExhausted
        );
        assert!(reopened.user_by_username("admin@avic").is_err());
        let state_revision = reopened
            .with_database(false, |database| Ok(database.bootstrap_revision))
            .unwrap();

        let replacement = issue_bootstrap_challenge_token().unwrap();
        reopened
            .reissue_bootstrap_challenge(&replacement, state_revision, 200, 500)
            .unwrap();
        let replacement_secret = replacement.expose().to_owned();
        reopened
            .bootstrap_first_admin(&replacement_secret, first_admin_user(), 210)
            .unwrap();
        assert_eq!(reopened.rbac_snapshot().unwrap().revision, 1);
    }

    #[test]
    fn bootstrap_expiry_is_durable_and_requires_local_reissue() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        let challenge = issue_bootstrap_challenge_token().unwrap();
        let secret = challenge.expose().to_owned();
        store
            .provision_bootstrap_challenge(&challenge, 100, 200)
            .unwrap();

        assert_eq!(
            store.bootstrap_first_admin(&secret, first_admin_user(), 200),
            Err(SecurityStoreError::BootstrapExpired)
        );
        let state_revision = store
            .with_database(false, |database| Ok(database.bootstrap_revision))
            .unwrap();
        let replacement = issue_bootstrap_challenge_token().unwrap();
        store
            .reissue_bootstrap_challenge(&replacement, state_revision, 201, 600)
            .unwrap();
        let replacement_secret = replacement.expose().to_owned();
        store
            .bootstrap_first_admin(&replacement_secret, first_admin_user(), 202)
            .unwrap();
        assert_eq!(store.rbac_snapshot().unwrap().revision, 1);
    }

    #[test]
    fn concurrent_bootstrap_attempts_have_exactly_one_winner() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        let challenge = issue_bootstrap_challenge_token().unwrap();
        let secret = challenge.expose().to_owned();
        store
            .provision_bootstrap_challenge(&challenge, 100, 400)
            .unwrap();

        let first_store = store.clone();
        let first_secret = secret.clone();
        let first = thread::spawn(move || {
            first_store.bootstrap_first_admin(&first_secret, first_admin_user(), 200)
        });
        let second_store = store.clone();
        let second_secret = secret.clone();
        let second = thread::spawn(move || {
            second_store.bootstrap_first_admin(
                &second_secret,
                UserRecord::new(
                    "admin-02",
                    "second-admin@avic",
                    hash_password("second admin secure password phrase").unwrap(),
                    100,
                )
                .unwrap(),
                200,
            )
        });
        let results = [first.join().unwrap(), second.join().unwrap()];
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(store.rbac_snapshot().unwrap().revision, 1);
        let database = store
            .with_database(false, |database| {
                Ok((
                    database.users.len(),
                    database.grants.len(),
                    database.bootstrap_consumed,
                ))
            })
            .unwrap();
        assert_eq!(database, (1, 1, true));
    }

    #[test]
    fn normal_user_creation_is_blocked_while_bootstrap_challenge_is_armed() {
        let root = tempdir().unwrap();
        let store = UserSessionStore::open(root.path()).unwrap();
        let challenge = issue_bootstrap_challenge_token().unwrap();
        store
            .provision_bootstrap_challenge(&challenge, 100, 400)
            .unwrap();

        assert_eq!(
            store.create_user(first_admin_user()),
            Err(SecurityStoreError::BootstrapClosed)
        );
        assert!(store.user_by_username("admin@avic").is_err());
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

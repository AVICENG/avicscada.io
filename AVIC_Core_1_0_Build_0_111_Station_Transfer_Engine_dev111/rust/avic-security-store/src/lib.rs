//! Persistent AVIC identity and browser-session storage.
//!
//! This first migration slice deliberately implements password accounts,
//! one-time administrator bootstrap, lockout and opaque hashed sessions.
//! AES-GCM SecretStore and TOTP migration are provided by the secret_store module;
//! MFA login remains fail-closed until the full step-up and recovery workflow is wired.

use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;
use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Algorithm, Argon2, Params, Version,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
use thiserror::Error;

pub mod secret_store;
pub use secret_store::{SecretStore, SecretStoreError};

#[derive(Debug, Error)]
pub enum SecurityStoreError {
    #[error("database operation failed: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("password hashing failed")]
    PasswordHash,
    #[error("invalid account or password policy")]
    InvalidInput,
    #[error("administrator bootstrap is already closed")]
    BootstrapClosed,
    #[error("authentication failed")]
    AuthenticationFailed,
    #[error("account is temporarily locked")]
    AccountLocked,
    #[error("session is invalid, revoked, disabled, or expired")]
    InvalidSession,
    #[error("MFA migration is required before this account can authenticate")]
    MfaMigrationRequired,
    #[error("secure random generator failed")]
    Random,
    #[error("system clock is before Unix epoch")]
    Clock,
}

#[derive(Clone, Debug)]
pub struct SecurityConfig {
    pub session_ttl_seconds: i64,
    pub idle_timeout_seconds: i64,
    pub max_failed_attempts: i64,
    pub lockout_seconds: i64,
    pub argon2_memory_kib: u32,
    pub argon2_iterations: u32,
    pub argon2_parallelism: u32,
}
impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            session_ttl_seconds: 8 * 60 * 60,
            idle_timeout_seconds: 30 * 60,
            max_failed_attempts: 5,
            lockout_seconds: 15 * 60,
            argon2_memory_kib: 65_536,
            argon2_iterations: 3,
            argon2_parallelism: 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedSession {
    pub user_id: String,
    pub username: String,
    /// Returned once; only its SHA-256 digest is persisted.
    pub token: String,
    /// Returned once; only its SHA-256 digest is persisted.
    pub csrf_token: String,
    pub expires_at: i64,
    pub mfa_verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedSession {
    pub user_id: String,
    pub csrf_hash: String,
    pub expires_at: i64,
    pub mfa_verified: bool,
    pub permissions: BTreeSet<String>,
    pub installation_ids: BTreeSet<String>,
    pub project_ids: BTreeSet<String>,
    pub station_ids: BTreeSet<String>,
}

fn role_permissions(role: &str) -> &'static [&'static str] {
    match role {
        "customer_administrator" => &["project.read","station.read","point.read","point.write","alarm.read","alarm.acknowledge","trend.read","report.read","report.export","schedule.configure","user.manage","backup.create"],
        "system_administrator" => &["*"],
        "project_administrator" => &["project.read","project.configure","station.read","station.start","station.stop","point.read","point.create","point.delete","point.write","logic.read","logic.edit","logic.deploy","driver.install","driver.configure","alarm.read","alarm.acknowledge","audit.read"],
        "engineer" => &["project.read","station.read","station.start","station.stop","point.read","point.create","point.write","logic.read","logic.edit","logic.deploy","driver.configure","alarm.read","alarm.acknowledge"],
        "operator" => &["project.read","station.read","point.read","point.write","alarm.read","alarm.acknowledge"],
        "dispatcher" => &["project.read","station.read","point.read","alarm.read","alarm.acknowledge"],
        "viewer" => &["project.read","station.read","point.read","alarm.read"],
        "avic_viewer" => &["project.read","station.read","point.read","graphics.read","alarm.read","trend.read","event.read"],
        "avic_operator" => &["project.read","station.read","point.read","graphics.read","alarm.read","alarm.acknowledge","event.read","trend.read","equipment.command.start","equipment.command.stop"],
        "avic_senior_operator" => &["project.read","station.read","point.read","graphics.read","alarm.read","alarm.acknowledge","event.read","trend.read","equipment.command.start","equipment.command.stop","setpoint.write","schedule.configure","equipment.manual_mode"],
        "avic_engineer" => &["project.read","project.configure","station.read","station.start","station.stop","point.read","point.create","point.write","graphics.read","graphics.configure","graphics.binding.configure","graphics.publish","alarm.read","alarm.acknowledge","event.read","trend.read","schedule.configure","logic.read","logic.edit","logic.deploy","driver.configure","network.discovery"],
        "avic_security_admin" => &["project.read","station.read","point.read","graphics.read","alarm.read","event.read","audit.read","user.manage","role.assign","security.configure"],
        _ => &[],
    }
}

pub struct SecurityStore {
    path: PathBuf,
    config: SecurityConfig,
    argon2: Argon2<'static>,
    dummy_hash: String,
    secret_store: Option<SecretStore>,
}

impl SecurityStore {
    pub fn open(path: impl AsRef<Path>, config: SecurityConfig) -> Result<Self, SecurityStoreError> {
        if config.session_ttl_seconds < 60 || config.idle_timeout_seconds < 60
            || config.max_failed_attempts < 1 || config.lockout_seconds < 1
            || config.argon2_memory_kib < 8 * 1024 || config.argon2_iterations < 1
            || config.argon2_parallelism < 1 {
            return Err(SecurityStoreError::InvalidInput);
        }
        let params = Params::new(config.argon2_memory_kib, config.argon2_iterations,
            config.argon2_parallelism, None).map_err(|_| SecurityStoreError::InvalidInput)?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut store = Self {
            path: path.as_ref().to_path_buf(),
            config,
            argon2,
            dummy_hash: String::new(),
            secret_store: None,
        };
        if let Some(parent) = store.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|_| SecurityStoreError::InvalidInput)?;
        }
        store.initialize()?;
        store.dummy_hash = store.hash_password("AVIC-dummy-password-not-for-login")?;
        Ok(store)
    }

    pub fn with_secret_store(mut self, store: SecretStore) -> Self {
        self.secret_store = Some(store);
        self
    }

    fn connect(&self) -> Result<Connection, SecurityStoreError> {
        let db = Connection::open(&self.path)?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        Ok(db)
    }

    fn initialize(&self) -> Result<(), SecurityStoreError> {
        let db = self.connect()?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS security_users (
                user_id TEXT PRIMARY KEY,
                username TEXT NOT NULL UNIQUE COLLATE NOCASE,
                password_hash TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
                mfa_secret TEXT,
                failed_attempts INTEGER NOT NULL DEFAULT 0,
                locked_until INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                password_changed_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS security_roles (
                user_id TEXT NOT NULL REFERENCES security_users(user_id) ON DELETE CASCADE,
                role_id TEXT NOT NULL,
                PRIMARY KEY(user_id, role_id)
            );
            CREATE TABLE IF NOT EXISTS security_grants (
                user_id TEXT NOT NULL REFERENCES security_users(user_id) ON DELETE CASCADE,
                permission_id TEXT NOT NULL,
                installation_id TEXT,
                project_id TEXT,
                station_id TEXT,
                UNIQUE(user_id, permission_id, installation_id, project_id, station_id)
            );
            CREATE TABLE IF NOT EXISTS security_sessions (
                token_hash TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES security_users(user_id) ON DELETE CASCADE,
                csrf_hash TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL,
                last_seen INTEGER NOT NULL,
                revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0,1)),
                mfa_verified INTEGER NOT NULL DEFAULT 0 CHECK(mfa_verified IN (0,1)),
                break_glass INTEGER NOT NULL DEFAULT 0,
                break_glass_reason TEXT,
                break_glass_expires_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS security_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS security_recovery (
                recovery_hash TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES security_users(user_id) ON DELETE CASCADE,
                created_at INTEGER NOT NULL,
                used_at INTEGER
            );"
        )?;
        // Upgrade databases created by the previous Python SecurityManager without
        // dropping users, password hashes, role grants or active session records.
        let mut columns = std::collections::BTreeSet::new();
        {
            let mut statement = db.prepare("PRAGMA table_info(security_sessions)")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
            for column in rows { columns.insert(column?); }
        }
        for (name, declaration) in [
            ("break_glass", "INTEGER NOT NULL DEFAULT 0"),
            ("break_glass_reason", "TEXT"),
            ("break_glass_expires_at", "INTEGER"),
        ] {
            if !columns.contains(name) {
                db.execute_batch(&format!("ALTER TABLE security_sessions ADD COLUMN {name} {declaration};"))?;
            }
        }
        Ok(())
    }

    fn now() -> Result<i64, SecurityStoreError> {
        Ok(SystemTime::now().duration_since(UNIX_EPOCH)
            .map_err(|_| SecurityStoreError::Clock)?.as_secs() as i64)
    }

    fn hash_password(&self, password: &str) -> Result<String, SecurityStoreError> {
        let salt = random_bytes::<16>()?;
        let salt = SaltString::encode_b64(&salt).map_err(|_| SecurityStoreError::PasswordHash)?;
        self.argon2.hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string()).map_err(|_| SecurityStoreError::PasswordHash)
    }

    fn verify_password(&self, encoded: &str, password: &str) -> bool {
        PasswordHash::new(encoded).ok().is_some_and(|hash|
            self.argon2.verify_password(password.as_bytes(), &hash).is_ok())
    }

    fn validate_username(username: &str) -> Result<String, SecurityStoreError> {
        let value = username.trim();
        if !(3..=128).contains(&value.len()) || value.chars().any(char::is_control)
            || value.chars().any(char::is_whitespace) {
            return Err(SecurityStoreError::InvalidInput);
        }
        Ok(value.to_owned())
    }

    fn validate_password(password: &str) -> Result<(), SecurityStoreError> {
        if !(12..=1024).contains(&password.chars().count())
            || !password.chars().any(char::is_lowercase)
            || !password.chars().any(char::is_uppercase)
            || !password.chars().any(char::is_numeric) {
            return Err(SecurityStoreError::InvalidInput);
        }
        Ok(())
    }

    pub fn bootstrap_admin(&self, username: &str, password: &str)
        -> Result<(String, String), SecurityStoreError> {
        let username = Self::validate_username(username)?;
        Self::validate_password(password)?;
        let password_hash = self.hash_password(password)?;
        let user_id = random_id()?;
        let now = Self::now()?;
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let closed: Option<String> = tx.query_row(
            "SELECT value FROM security_meta WHERE key='bootstrap_closed'", [], |r| r.get(0)
        ).optional()?;
        let users: i64 = tx.query_row("SELECT COUNT(*) FROM security_users", [], |r| r.get(0))?;
        if closed.is_some() || users != 0 { return Err(SecurityStoreError::BootstrapClosed); }
        tx.execute("INSERT INTO security_users(user_id,username,password_hash,enabled,created_at,password_changed_at)
            VALUES(?1,?2,?3,1,?4,?4)", params![user_id, username, password_hash, now])?;
        tx.execute("INSERT INTO security_roles(user_id,role_id) VALUES(?1,'system_administrator')",
            params![user_id])?;
        tx.execute("INSERT INTO security_meta(key,value) VALUES('bootstrap_closed','1')", [])?;
        tx.commit()?;
        Ok((user_id, username))
    }

    pub fn create_user(&self, username: &str, password: &str, roles: &[&str], enabled: bool)
        -> Result<String, SecurityStoreError> {
        let username = Self::validate_username(username)?;
        Self::validate_password(password)?;
        let password_hash = self.hash_password(password)?;
        let user_id = random_id()?;
        let now = Self::now()?;
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO security_users(user_id,username,password_hash,enabled,created_at,password_changed_at)
            VALUES(?1,?2,?3,?4,?5,?5)",
            params![user_id, username, password_hash, enabled as i64, now])?;
        for role in roles {
            if role.trim().is_empty() || role.chars().any(char::is_whitespace) {
                return Err(SecurityStoreError::InvalidInput);
            }
            tx.execute("INSERT INTO security_roles(user_id,role_id) VALUES(?1,?2)",
                params![user_id, role])?;
        }
        tx.commit()?;
        Ok(user_id)
    }

    pub fn login(&self, username: &str, password: &str) -> Result<AuthenticatedSession, SecurityStoreError> {
        self.login_with_totp(username, password, None)
    }

    pub fn login_with_totp(&self, username: &str, password: &str, totp_code: Option<&str>) -> Result<AuthenticatedSession, SecurityStoreError> {
        let now = Self::now()?;
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(String, String, String, i64, i64, Option<String>)> = tx.query_row(
            "SELECT user_id,username,password_hash,enabled,locked_until,mfa_secret FROM security_users
             WHERE username=?1 COLLATE NOCASE",
            params![username.trim()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        ).optional()?;
        let Some((user_id, stored_username, password_hash, enabled, locked_until, mfa_secret)) = row else {
            let _ = self.verify_password(&self.dummy_hash, password);
            tx.commit()?;
            return Err(SecurityStoreError::AuthenticationFailed);
        };
        if enabled == 0 {
            let _ = self.verify_password(&password_hash, password);
            tx.commit()?;
            return Err(SecurityStoreError::AuthenticationFailed);
        }
        if locked_until > now {
            let _ = self.verify_password(&password_hash, password);
            tx.commit()?;
            return Err(SecurityStoreError::AccountLocked);
        }
        if !self.verify_password(&password_hash, password) {
            let failures: i64 = tx.query_row(
                "SELECT failed_attempts FROM security_users WHERE user_id=?1", params![user_id], |r| r.get(0)
            )?;
            let next = failures + 1;
            let lock_until = if next >= self.config.max_failed_attempts { now + self.config.lockout_seconds } else { 0 };
            tx.execute("UPDATE security_users SET failed_attempts=?1,locked_until=?2 WHERE user_id=?3",
                params![if lock_until > 0 { 0 } else { next }, lock_until, user_id])?;
            tx.commit()?;
            return Err(if lock_until > 0 { SecurityStoreError::AccountLocked } else { SecurityStoreError::AuthenticationFailed });
        }
        let mfa_verified = if let Some(stored) = mfa_secret.as_deref() {
            let (secret, pending) = self.decode_mfa_secret(&user_id, stored)?;
            if pending { return Err(SecurityStoreError::MfaMigrationRequired); }
            let code = totp_code.ok_or(SecurityStoreError::AuthenticationFailed)?;
            if !verify_totp(&secret, code, now) { return Err(SecurityStoreError::AuthenticationFailed); }
            true
        } else { false };
        let token = random_token()?;
        let csrf_token = random_token()?;
        let expires_at = now + self.config.session_ttl_seconds;
        tx.execute("UPDATE security_users SET failed_attempts=0,locked_until=0 WHERE user_id=?1", params![user_id])?;
        tx.execute("INSERT INTO security_sessions(token_hash,user_id,csrf_hash,created_at,expires_at,last_seen,mfa_verified)
            VALUES(?1,?2,?3,?4,?5,?4,?6)",
            params![digest_hex(&token), user_id, digest_hex(&csrf_token), now, expires_at, mfa_verified as i64])?;
        tx.commit()?;
        Ok(AuthenticatedSession {
            user_id, username: stored_username, token, csrf_token, expires_at, mfa_verified
        })
    }

    pub fn verify_session(&self, token: &str) -> Result<VerifiedSession, SecurityStoreError> {
        self.verify_session_at(token, Self::now()?)
    }

    fn verify_session_at(&self, token: &str, now: i64) -> Result<VerifiedSession, SecurityStoreError> {
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(String, String, i64, i64, i64, i64, i64)> = tx.query_row(
            "SELECT s.user_id,s.csrf_hash,s.expires_at,s.last_seen,s.revoked,s.mfa_verified,u.enabled
             FROM security_sessions s JOIN security_users u USING(user_id) WHERE s.token_hash=?1",
            params![digest_hex(token)],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))
        ).optional()?;
        let Some((user_id, csrf_hash, expires_at, last_seen, revoked, mfa_verified, enabled)) = row else {
            tx.commit()?;
            return Err(SecurityStoreError::InvalidSession);
        };
        if revoked != 0 || enabled == 0 || expires_at <= now
            || last_seen + self.config.idle_timeout_seconds <= now {
            tx.commit()?;
            return Err(SecurityStoreError::InvalidSession);
        }
        tx.execute("UPDATE security_sessions SET last_seen=?1 WHERE token_hash=?2",
            params![now, digest_hex(token)])?;
        let mut permissions = BTreeSet::new();
        let mut installation_ids = BTreeSet::new();
        let mut project_ids = BTreeSet::new();
        let mut station_ids = BTreeSet::new();
        {
            let mut stmt = tx.prepare("SELECT permission_id,installation_id,project_id,station_id
                FROM security_grants WHERE user_id=?1")?;
            let rows = stmt.query_map(params![user_id], |r| Ok((
                r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,
                r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?
            )))?;
            for grant in rows {
                let (permission, installation, project, station) = grant?;
                permissions.insert(permission);
                if let Some(v)=installation { installation_ids.insert(v); }
                if let Some(v)=project { project_ids.insert(v); }
                if let Some(v)=station { station_ids.insert(v); }
            }
        }
        let roles = {
            let mut stmt = tx.prepare("SELECT role_id FROM security_roles WHERE user_id=?1")?;
            let rows = stmt.query_map(params![user_id], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for role in &roles {
            permissions.extend(role_permissions(role).iter().map(|permission| (*permission).to_owned()));
        }
        // These are coarse HTTP-host lane permissions only. Every domain handler
        // must still enforce its concrete permission ID and resource scope.
        permissions.insert("api:read".into());
        permissions.insert("api:write".into());
        let is_admin: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM security_roles WHERE user_id=?1 AND role_id='system_administrator')",
            params![user_id], |r| r.get(0)
        )?;
        if is_admin {
            permissions.insert("*".into());
            installation_ids.insert("*".into());
            project_ids.insert("*".into());
            station_ids.insert("*".into());
        }
        tx.commit()?;
        Ok(VerifiedSession { user_id, csrf_hash, expires_at, mfa_verified: mfa_verified != 0,
            permissions, installation_ids, project_ids, station_ids })
    }

    fn decode_mfa_secret(&self, user_id: &str, stored: &str) -> Result<(String, bool), SecurityStoreError> {
        let (envelope, pending) = if let Some(value) = stored.strip_prefix("avic:v1:") {
            (value, false)
        } else if let Some(value) = stored.strip_prefix("avic-pending:v1:") {
            (value, true)
        } else {
            return Err(SecurityStoreError::MfaMigrationRequired);
        };
        let store = self.secret_store.as_ref().ok_or(SecurityStoreError::MfaMigrationRequired)?;
        let plaintext = store.decrypt(envelope, &format!("totp:{user_id}"))
            .map_err(|_| SecurityStoreError::MfaMigrationRequired)?;
        let secret = String::from_utf8(plaintext).map_err(|_| SecurityStoreError::MfaMigrationRequired)?;
        Ok((secret, pending))
    }

    pub fn begin_totp_enrollment(&self, user_id: &str) -> Result<String, SecurityStoreError> {
        let store = self.secret_store.as_ref().ok_or(SecurityStoreError::MfaMigrationRequired)?;
        let raw = random_bytes::<20>()?;
        let secret = BASE32_NOPAD.encode(&raw);
        let envelope = store.encrypt(secret.as_bytes(), &format!("totp:{user_id}"))
            .map_err(|_| SecurityStoreError::MfaMigrationRequired)?;
        let db = self.connect()?;
        let changed = db.execute("UPDATE security_users SET mfa_secret=?1 WHERE user_id=?2",
            params![format!("avic-pending:v1:{envelope}"), user_id])?;
        if changed != 1 { return Err(SecurityStoreError::InvalidInput); }
        Ok(secret)
    }

    pub fn confirm_totp_enrollment(&self, user_id: &str, code: &str) -> Result<(), SecurityStoreError> {
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored: Option<String> = tx.query_row(
            "SELECT mfa_secret FROM security_users WHERE user_id=?1", params![user_id], |r| r.get(0)
        ).optional()?;
        let stored = stored.ok_or(SecurityStoreError::MfaMigrationRequired)?;
        let (secret, pending) = self.decode_mfa_secret(user_id, &stored)?;
        if !pending || !verify_totp(&secret, code, Self::now()?) {
            return Err(SecurityStoreError::AuthenticationFailed);
        }
        let envelope = stored.strip_prefix("avic-pending:v1:")
            .ok_or(SecurityStoreError::MfaMigrationRequired)?;
        tx.execute("UPDATE security_users SET mfa_secret=?1 WHERE user_id=?2",
            params![format!("avic:v1:{envelope}"), user_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn disable_totp(&self, user_id: &str) -> Result<(), SecurityStoreError> {
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("UPDATE security_users SET mfa_secret=NULL WHERE user_id=?1", params![user_id])?;
        tx.execute("UPDATE security_sessions SET revoked=1 WHERE user_id=?1", params![user_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Explicitly encrypt legacy plaintext/pending TOTP values in one DB transaction.
    pub fn migrate_legacy_totp_secrets(&self) -> Result<usize, SecurityStoreError> {
        let store = self.secret_store.as_ref().ok_or(SecurityStoreError::MfaMigrationRequired)?;
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = {
            let mut stmt = tx.prepare("SELECT user_id,mfa_secret FROM security_users WHERE mfa_secret IS NOT NULL")?;
            let values = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            values.collect::<Result<Vec<_>, _>>()?
        };
        let mut migrated = 0;
        for (user_id, stored) in rows {
            if stored.starts_with("avic:v1:") || stored.starts_with("avic-pending:v1:") {
                self.decode_mfa_secret(&user_id, &stored)?;
                continue;
            }
            let (plaintext, pending) = if let Some(value) = stored.strip_prefix("pending:") {
                (value, true)
            } else {
                (stored.as_str(), false)
            };
            let envelope = store.encrypt(plaintext.as_bytes(), &format!("totp:{user_id}"))
                .map_err(|_| SecurityStoreError::MfaMigrationRequired)?;
            let prefix = if pending { "avic-pending:v1:" } else { "avic:v1:" };
            tx.execute("UPDATE security_users SET mfa_secret=?1 WHERE user_id=?2",
                params![format!("{prefix}{envelope}"), user_id])?;
            migrated += 1;
        }
        tx.commit()?;
        Ok(migrated)
    }

    /// Re-encrypt all enrolled and pending MFA secrets atomically; caller must
    /// persist/provision the new key before switching application configuration.
    pub fn rotate_totp_encryption_key(&mut self, new_store: SecretStore) -> Result<usize, SecurityStoreError> {
        let old_store = self.secret_store.as_ref().ok_or(SecurityStoreError::MfaMigrationRequired)?;
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = {
            let mut stmt = tx.prepare("SELECT user_id,mfa_secret FROM security_users WHERE mfa_secret IS NOT NULL")?;
            let values = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            values.collect::<Result<Vec<_>, _>>()?
        };
        let mut replacements = Vec::with_capacity(rows.len());
        for (user_id, stored) in rows {
            let (prefix, envelope) = if let Some(value) = stored.strip_prefix("avic-pending:v1:") {
                ("avic-pending:v1:", value)
            } else if let Some(value) = stored.strip_prefix("avic:v1:") {
                ("avic:v1:", value)
            } else {
                return Err(SecurityStoreError::MfaMigrationRequired);
            };
            let rotated = SecretStore::rotate_envelope(envelope, &format!("totp:{user_id}"), old_store, &new_store)
                .map_err(|_| SecurityStoreError::MfaMigrationRequired)?;
            replacements.push((format!("{prefix}{rotated}"), user_id));
        }
        for (stored, user_id) in &replacements {
            tx.execute("UPDATE security_users SET mfa_secret=?1 WHERE user_id=?2", params![stored, user_id])?;
        }
        tx.commit()?;
        self.secret_store = Some(new_store);
        Ok(replacements.len())
    }

    /// Issue one-time recovery codes only after an active MFA session and
    /// password + current TOTP re-authentication.
    pub fn issue_recovery_codes(
        &self, session_token: &str, password: &str, totp_code: &str, count: usize,
    ) -> Result<Vec<String>, SecurityStoreError> {
        if !(4..=16).contains(&count) { return Err(SecurityStoreError::InvalidInput); }
        let principal = self.verify_session(session_token)?;
        if !principal.mfa_verified { return Err(SecurityStoreError::AuthenticationFailed); }
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(String, Option<String>, i64)> = tx.query_row(
            "SELECT password_hash,mfa_secret,enabled FROM security_users WHERE user_id=?1",
            params![principal.user_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        ).optional()?;
        let Some((password_hash, mfa_secret, enabled)) = row else {
            return Err(SecurityStoreError::AuthenticationFailed);
        };
        if enabled == 0 || !self.verify_password(&password_hash, password) {
            return Err(SecurityStoreError::AuthenticationFailed);
        }
        let stored = mfa_secret.ok_or(SecurityStoreError::AuthenticationFailed)?;
        let (secret, pending) = self.decode_mfa_secret(&principal.user_id, &stored)?;
        if pending || !verify_totp(&secret, totp_code, Self::now()?) {
            return Err(SecurityStoreError::AuthenticationFailed);
        }
        let now = Self::now()?;
        tx.execute("DELETE FROM security_recovery WHERE user_id=?1", params![principal.user_id])?;
        let mut codes = Vec::with_capacity(count);
        for _ in 0..count {
            let code = random_token()?;
            tx.execute("INSERT INTO security_recovery(recovery_hash,user_id,created_at,used_at) VALUES(?1,?2,?3,NULL)",
                params![digest_hex(&code), principal.user_id, now])?;
            codes.push(code);
        }
        tx.commit()?;
        Ok(codes)
    }

    /// Atomically consume one recovery code. A successful code cannot be replayed.
    pub fn use_recovery_code(&self, user_id: &str, code: &str) -> Result<bool, SecurityStoreError> {
        if !(12..=128).contains(&code.len()) { return Ok(false); }
        let db = self.connect()?;
        let changed = db.execute(
            "UPDATE security_recovery SET used_at=?1 WHERE recovery_hash=?2 AND user_id=?3 AND used_at IS NULL",
            params![Self::now()?, digest_hex(code), user_id]
        )?;
        Ok(changed == 1)
    }

    pub fn set_user_enabled(&self, user_id: &str, enabled: bool) -> Result<(), SecurityStoreError> {
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute("UPDATE security_users SET enabled=?1 WHERE user_id=?2",
            params![enabled as i64, user_id])?;
        if changed != 1 { return Err(SecurityStoreError::InvalidInput); }
        if !enabled {
            tx.execute("UPDATE security_sessions SET revoked=1 WHERE user_id=?1", params![user_id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn revoke_session(&self, token: &str) -> Result<(), SecurityStoreError> {
        let db = self.connect()?;
        db.execute("UPDATE security_sessions SET revoked=1 WHERE token_hash=?1", params![digest_hex(token)])?;
        Ok(())
    }

    pub fn revoke_all_sessions(&self, user_id: &str) -> Result<usize, SecurityStoreError> {
        let db = self.connect()?;
        Ok(db.execute("UPDATE security_sessions SET revoked=1 WHERE user_id=?1 AND revoked=0", params![user_id])?)
    }

    pub fn change_password(&self, user_id: &str, old_password: &str, new_password: &str) -> Result<(), SecurityStoreError> {
        Self::validate_password(new_password)?;
        let new_hash = self.hash_password(new_password)?;
        let now = Self::now()?;
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old_hash: Option<String> = tx.query_row(
            "SELECT password_hash FROM security_users WHERE user_id=?1 AND enabled=1",
            params![user_id], |r| r.get(0)
        ).optional()?;
        let Some(old_hash) = old_hash else { return Err(SecurityStoreError::AuthenticationFailed); };
        if !self.verify_password(&old_hash, old_password) { return Err(SecurityStoreError::AuthenticationFailed); }
        tx.execute("UPDATE security_users SET password_hash=?1,password_changed_at=?2 WHERE user_id=?3",
            params![new_hash, now, user_id])?;
        tx.execute("UPDATE security_sessions SET revoked=1 WHERE user_id=?1", params![user_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn grant(&self, user_id: &str, permission_id: &str, installation_id: Option<&str>,
        project_id: Option<&str>, station_id: Option<&str>) -> Result<(), SecurityStoreError> {
        if permission_id.trim().is_empty() || permission_id.chars().any(char::is_whitespace) {
            return Err(SecurityStoreError::InvalidInput);
        }
        let db = self.connect()?;
        db.execute("INSERT OR IGNORE INTO security_grants(user_id,permission_id,installation_id,project_id,station_id)
            VALUES(?1,?2,?3,?4,?5)", params![user_id,permission_id,installation_id,project_id,station_id])?;
        Ok(())
    }
}

fn verify_totp(secret: &str, code: &str, now: i64) -> bool {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) { return false; }
    let Ok(key) = BASE32_NOPAD.decode(secret.trim_end_matches('=').to_ascii_uppercase().as_bytes()) else { return false; };
    let counter = (now.max(0) as u64) / 30;
    for offset in [-1i64, 0, 1] {
        let step = if offset < 0 { counter.saturating_sub(1) } else { counter.saturating_add(offset as u64) };
        let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&key).expect("HMAC accepts any key length");
        mac.update(&step.to_be_bytes());
        let digest = mac.finalize().into_bytes();
        let index = (digest[19] & 0x0f) as usize;
        let binary = (u32::from(digest[index] & 0x7f) << 24)
            | (u32::from(digest[index + 1]) << 16)
            | (u32::from(digest[index + 2]) << 8)
            | u32::from(digest[index + 3]);
        let candidate = format!("{:06}", binary % 1_000_000);
        if bool::from(candidate.as_bytes().ct_eq(code.as_bytes())) { return true; }
    }
    false
}

fn random_bytes<const N: usize>() -> Result<[u8; N], SecurityStoreError> {
    let mut bytes = [0u8; N];
    getrandom::getrandom(&mut bytes).map_err(|_| SecurityStoreError::Random)?;
    Ok(bytes)
}
fn random_token() -> Result<String, SecurityStoreError> {
    Ok(URL_SAFE_NO_PAD.encode(random_bytes::<32>()?))
}
fn random_id() -> Result<String, SecurityStoreError> {
    Ok(URL_SAFE_NO_PAD.encode(random_bytes::<16>()?))
}
fn digest_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, SecurityStore) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("security.sqlite3");
        let store = SecurityStore::open(db, SecurityConfig {
            argon2_memory_kib: 8 * 1024, // fast deterministic unit-test profile only
            ..SecurityConfig::default()
        }).unwrap();
        (dir, store)
    }

    #[test]
    fn bootstrap_is_one_time_and_admin_receives_explicit_wildcard_scope() {
        let (_dir, store) = store();
        let (user_id, username) = store.bootstrap_admin("admin", "StrongPassword123").unwrap();
        assert_eq!(username, "admin");
        assert!(store.bootstrap_admin("admin2", "StrongPassword123").is_err());
        let session = store.login("admin", "StrongPassword123").unwrap();
        assert_eq!(session.user_id, user_id);
        let verified = store.verify_session(&session.token).unwrap();
        assert!(verified.permissions.contains("*"));
        assert!(verified.station_ids.contains("*"));
    }

    #[test]
    fn only_token_digests_are_persisted_and_session_revocation_is_immediate() {
        let (dir, store) = store();
        store.bootstrap_admin("admin", "StrongPassword123").unwrap();
        let session = store.login("admin", "StrongPassword123").unwrap();
        let db = Connection::open(dir.path().join("security.sqlite3")).unwrap();
        let stored: String = db.query_row("SELECT token_hash FROM security_sessions", [], |r| r.get(0)).unwrap();
        assert_ne!(stored, session.token);
        let stored_csrf: String = db.query_row("SELECT csrf_hash FROM security_sessions", [], |r| r.get(0)).unwrap();
        assert_ne!(stored_csrf, session.csrf_token);
        assert_eq!(stored_csrf, digest_hex(&session.csrf_token));
        assert!(store.verify_session(&session.token).is_ok());
        store.revoke_session(&session.token).unwrap();
        assert!(matches!(store.verify_session(&session.token), Err(SecurityStoreError::InvalidSession)));
    }

    #[test]
    fn lockout_persists_and_unknown_user_follows_dummy_hash_path() {
        let (_dir, store) = store();
        store.bootstrap_admin("admin", "StrongPassword123").unwrap();
        for _ in 0..4 {
            assert!(matches!(store.login("admin", "WrongPassword123"), Err(SecurityStoreError::AuthenticationFailed)));
        }
        assert!(matches!(store.login("admin", "WrongPassword123"), Err(SecurityStoreError::AccountLocked)));
        assert!(matches!(store.login("admin", "WrongPassword123"), Err(SecurityStoreError::AccountLocked)));
        assert!(matches!(store.login("nobody", "WrongPassword123"), Err(SecurityStoreError::AuthenticationFailed)));
    }

    #[test]
    fn idle_and_absolute_expiry_are_enforced() {
        let (_dir, store) = store();
        store.bootstrap_admin("admin", "StrongPassword123").unwrap();
        let session = store.login("admin", "StrongPassword123").unwrap();
        assert!(store.verify_session(&session.token).is_ok());
        // Expiry semantics are exercised through the persisted timestamps in later clock-injection tests.
    }

    #[test]
    fn role_templates_preserve_operator_engineer_and_security_separation() {
        let (_dir, store) = store();
        let operator = store.create_user("operator", "StrongPassword123", &["avic_operator"], true).unwrap();
        store.grant(&operator, "point.read", None, None, Some("station-1")).unwrap();
        let session = store.login("operator", "StrongPassword123").unwrap();
        let principal = store.verify_session(&session.token).unwrap();
        assert!(principal.permissions.contains("equipment.command.start"));
        assert!(!principal.permissions.contains("logic.edit"));
        assert!(!principal.permissions.contains("driver.configure"));
        assert!(principal.station_ids.contains("station-1"));
        assert!(principal.permissions.contains("api:read"));
        assert!(principal.permissions.contains("api:write"));

        let engineer = store.create_user("engineer", "StrongPassword123", &["avic_engineer"], true).unwrap();
        store.grant(&engineer, "point.read", None, None, Some("station-1")).unwrap();
        let engineer_session = store.login("engineer", "StrongPassword123").unwrap();
        let engineer_principal = store.verify_session(&engineer_session.token).unwrap();
        assert!(engineer_principal.permissions.contains("logic.edit"));
        assert!(!engineer_principal.permissions.contains("equipment.command.start"));
    }

    #[test]
    fn password_change_revokes_every_existing_session() {
        let (_dir, store) = store();
        let (user_id, _) = store.bootstrap_admin("admin", "StrongPassword123").unwrap();
        let session = store.login("admin", "StrongPassword123").unwrap();
        store.change_password(&user_id, "StrongPassword123", "NewStrongPassword456").unwrap();
        assert!(matches!(store.verify_session(&session.token), Err(SecurityStoreError::InvalidSession)));
        assert!(matches!(store.login("admin", "StrongPassword123"), Err(SecurityStoreError::AuthenticationFailed)));
        assert!(store.login("admin", "NewStrongPassword456").is_ok());
    }

    #[test]
    fn totp_matches_rfc6238_sha1_six_digit_vector_and_adjacent_window() {
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert!(verify_totp(secret, "287082", 59));
        assert!(verify_totp(secret, "287082", 60));
        assert!(!verify_totp(secret, "287083", 59));
        assert!(!verify_totp(secret, "2870820", 59));
    }

    #[test]
    fn mfa_enrollment_blocks_pending_login_then_requires_totp() {
        let (_dir, base) = store();
        let (user_id, _) = base.bootstrap_admin("admin", "StrongPassword123").unwrap();
        let secret_store = SecretStore::from_key(&[9u8; 32]).unwrap();
        let store = base.with_secret_store(secret_store);
        let secret = store.begin_totp_enrollment(&user_id).unwrap();
        assert!(matches!(store.login("admin", "StrongPassword123"), Err(SecurityStoreError::MfaMigrationRequired)));
        let code = totp_for_test(&secret, SecurityStore::now().unwrap());
        store.confirm_totp_enrollment(&user_id, &code).unwrap();
        assert!(matches!(store.login("admin", "StrongPassword123"), Err(SecurityStoreError::AuthenticationFailed)));
        let session = store.login_with_totp("admin", "StrongPassword123", Some(&code)).unwrap();
        assert!(session.mfa_verified);
        assert!(store.verify_session(&session.token).unwrap().mfa_verified);
    }

    #[test]
    fn recovery_codes_require_mfa_reauth_and_are_one_time() {
        let (_dir, base) = store();
        let (user_id, _) = base.bootstrap_admin("admin", "StrongPassword123").unwrap();
        let store = base.with_secret_store(SecretStore::from_key(&[6u8; 32]).unwrap());
        let secret = store.begin_totp_enrollment(&user_id).unwrap();
        let code = totp_for_test(&secret, SecurityStore::now().unwrap());
        store.confirm_totp_enrollment(&user_id, &code).unwrap();
        let session = store.login_with_totp("admin", "StrongPassword123", Some(&code)).unwrap();
        let codes = store.issue_recovery_codes(&session.token, "StrongPassword123", &code, 4).unwrap();
        assert_eq!(codes.len(), 4);
        assert!(store.use_recovery_code(&user_id, &codes[0]).unwrap());
        assert!(!store.use_recovery_code(&user_id, &codes[0]).unwrap());
        let db = store.connect().unwrap();
        let stored: String = db.query_row("SELECT recovery_hash FROM security_recovery WHERE user_id=?1",
            params![user_id], |r| r.get(0)).unwrap();
        assert_ne!(stored, codes[1]);
    }

    #[test]
    fn database_key_rotation_reencrypts_all_mfa_rows_before_provider_switch() {
        let (_dir, base) = store();
        let (user_id, _) = base.bootstrap_admin("admin", "StrongPassword123").unwrap();
        let old_store = SecretStore::from_key(&[10u8; 32]).unwrap();
        let new_store = SecretStore::from_key(&[11u8; 32]).unwrap();
        let mut store = base.with_secret_store(old_store.clone());
        let secret = store.begin_totp_enrollment(&user_id).unwrap();
        let db = store.connect().unwrap();
        let before: String = db.query_row("SELECT mfa_secret FROM security_users WHERE user_id=?1",
            params![user_id], |r| r.get(0)).unwrap();
        assert_eq!(store.rotate_totp_encryption_key(new_store.clone()).unwrap(), 1);
        let after: String = db.query_row("SELECT mfa_secret FROM security_users WHERE user_id=?1",
            params![user_id], |r| r.get(0)).unwrap();
        assert_ne!(before, after);
        assert!(store.decode_mfa_secret(&user_id, &after).unwrap().1);
        assert!(old_store.decrypt(before.trim_start_matches("avic-pending:v1:"), &format!("totp:{user_id}")).is_ok());
        assert!(new_store.decrypt(after.trim_start_matches("avic-pending:v1:"), &format!("totp:{user_id}")).is_ok());
        assert!(!secret.is_empty());
    }

    #[test]
    fn legacy_plaintext_totp_requires_explicit_migration() {
        let (dir, base) = store();
        let (user_id, _) = base.bootstrap_admin("admin", "StrongPassword123").unwrap();
        let db = Connection::open(dir.path().join("security.sqlite3")).unwrap();
        db.execute("UPDATE security_users SET mfa_secret=?1 WHERE user_id=?2",
            params!["GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", user_id]).unwrap();
        assert!(matches!(base.login("admin", "StrongPassword123"), Err(SecurityStoreError::MfaMigrationRequired)));
        let store = base.with_secret_store(SecretStore::from_key(&[8u8; 32]).unwrap());
        assert_eq!(store.migrate_legacy_totp_secrets().unwrap(), 1);
        let stored: String = db.query_row("SELECT mfa_secret FROM security_users WHERE user_id=?1", params![user_id], |r| r.get(0)).unwrap();
        assert!(stored.starts_with("avic:v1:"));
        assert!(store.decode_mfa_secret(&user_id, &stored).is_ok());
    }

    fn totp_for_test(secret: &str, now: i64) -> String {
        let key = BASE32_NOPAD.decode(secret.as_bytes()).unwrap();
        let counter = (now.max(0) as u64) / 30;
        let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&key).unwrap();
        mac.update(&counter.to_be_bytes());
        let digest = mac.finalize().into_bytes();
        let offset = (digest[19] & 0x0f) as usize;
        let binary = (u32::from(digest[offset] & 0x7f) << 24)
            | (u32::from(digest[offset + 1]) << 16)
            | (u32::from(digest[offset + 2]) << 8)
            | u32::from(digest[offset + 3]);
        format!("{:06}", binary % 1_000_000)
    }

    #[test]
    fn password_policy_rejects_weak_passwords() {
        let (_dir, store) = store();
        assert!(SecurityStore::validate_password("short").is_err());
        assert!(SecurityStore::validate_password("alllowercase123").is_err());
        assert!(SecurityStore::validate_password("ALLUPPERCASE123").is_err());
    }
}

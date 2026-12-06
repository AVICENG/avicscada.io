//! Fail-closed Workbench login service.
//!
//! This service is deliberately transport-agnostic. HTTP cookie policy,
//! origin checks, IP/network throttling, MFA and audit delivery are composed
//! by higher layers and are not implied by this module.

use crate::store::{SecurityStoreError, UserSessionStore};
use crate::{
    hash_csrf_token, hash_session_token, issue_session_tokens, verify_password,
    PasswordVerifierString, SecretToken, SecurityError, SessionRecord,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoginPolicy {
    pub max_failed_attempts: u32,
    pub lockout_seconds: u64,
    pub idle_timeout_seconds: u64,
    pub absolute_lifetime_seconds: u64,
}

impl LoginPolicy {
    pub fn validate(self) -> Result<Self, LoginError> {
        if self.max_failed_attempts == 0
            || self.lockout_seconds == 0
            || self.idle_timeout_seconds == 0
            || self.absolute_lifetime_seconds == 0
            || self.idle_timeout_seconds > self.absolute_lifetime_seconds
        {
            return Err(LoginError::InvalidConfiguration);
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginError {
    InvalidCredentials,
    InvalidConfiguration,
    Unavailable,
}

pub struct LoginSession {
    pub user_id: String,
    pub session_id: String,
    pub session_token: SecretToken,
    pub csrf_token: SecretToken,
    pub created_at_unix: u64,
    pub absolute_expires_at_unix: u64,
}

impl core::fmt::Debug for LoginSession {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LoginSession")
            .field("user_id", &self.user_id)
            .field("session_id", &self.session_id)
            .field("session_token", &"[REDACTED]")
            .field("csrf_token", &"[REDACTED]")
            .field("created_at_unix", &self.created_at_unix)
            .field("absolute_expires_at_unix", &self.absolute_expires_at_unix)
            .finish()
    }
}

pub struct LoginService {
    store: UserSessionStore,
    dummy_verifier: PasswordVerifierString,
    policy: LoginPolicy,
}

impl LoginService {
    /// The dummy verifier must be a valid Argon2id verifier generated during
    /// trusted service initialization. It is used for unknown usernames so
    /// that account discovery does not skip the expensive password check.
    pub fn new(
        store: UserSessionStore,
        dummy_verifier: PasswordVerifierString,
        policy: LoginPolicy,
    ) -> Result<Self, LoginError> {
        let policy = policy.validate()?;
        if !dummy_verifier.as_phc().starts_with("$argon2id$") {
            return Err(LoginError::InvalidConfiguration);
        }
        Ok(Self {
            store,
            dummy_verifier,
            policy,
        })
    }

    /// All credential failures return the same public error. Infrastructure
    /// failures are kept separate so callers can return a generic service
    /// unavailable response without exposing account state.
    pub fn login(
        &self,
        username: &str,
        password: &str,
        now_unix: u64,
    ) -> Result<LoginSession, LoginError> {
        let user = match self.store.user_by_username(username) {
            Ok(user) => user,
            Err(SecurityStoreError::UserNotFound | SecurityStoreError::InvalidUsername) => {
                let _ = verify_password(password, &self.dummy_verifier);
                return Err(LoginError::InvalidCredentials);
            }
            Err(_) => return Err(LoginError::Unavailable),
        };

        let password_matches = verify_password(password, &user.password_verifier).unwrap_or(false);

        if !password_matches {
            self.store
                .record_failed_login(
                    &user.user_id,
                    user.auth_epoch,
                    now_unix,
                    self.policy.max_failed_attempts,
                    self.policy.lockout_seconds,
                )
                .map_err(map_store_error)?;
            return Err(LoginError::InvalidCredentials);
        }

        if !user.enabled || user.locked_until_unix.is_some_and(|until| until > now_unix) {
            return Err(LoginError::InvalidCredentials);
        }

        // The repository re-checks auth_epoch and the exact verifier under its
        // process lock. A password change racing this login invalidates it.
        let current_user = self
            .store
            .clear_failed_login_state(
                &user.user_id,
                user.auth_epoch,
                &user.password_verifier,
                now_unix,
            )
            .map_err(map_store_error)?;

        let absolute_expires_at_unix = now_unix
            .checked_add(self.policy.absolute_lifetime_seconds)
            .ok_or(LoginError::Unavailable)?;
        let tokens = issue_session_tokens().map_err(map_crypto_error)?;
        let session_token_hash =
            hash_session_token(tokens.session.expose()).map_err(map_crypto_error)?;
        let csrf_token_hash = hash_csrf_token(tokens.csrf.expose()).map_err(map_crypto_error)?;
        let session_id = session_token_hash.to_hex();

        let record = SessionRecord {
            session_id: session_id.clone(),
            user_id: current_user.user_id.clone(),
            user_auth_epoch: current_user.auth_epoch,
            session_token_hash,
            csrf_token_hash,
            created_at_unix: now_unix,
            last_seen_at_unix: now_unix,
            absolute_expires_at_unix,
            idle_timeout_seconds: self.policy.idle_timeout_seconds,
            revoked_at_unix: None,
        };
        self.store.create_session(record).map_err(map_store_error)?;

        Ok(LoginSession {
            user_id: current_user.user_id,
            session_id,
            session_token: tokens.session,
            csrf_token: tokens.csrf,
            created_at_unix: now_unix,
            absolute_expires_at_unix,
        })
    }
}

fn map_store_error(error: SecurityStoreError) -> LoginError {
    match error {
        SecurityStoreError::UserNotFound
        | SecurityStoreError::InvalidUsername
        | SecurityStoreError::InvalidToken => LoginError::InvalidCredentials,
        _ => LoginError::Unavailable,
    }
}

fn map_crypto_error(_error: SecurityError) -> LoginError {
    LoginError::Unavailable
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hash_password, store::UserRecord, SessionValidity};
    use tempfile::tempdir;

    fn policy() -> LoginPolicy {
        LoginPolicy {
            max_failed_attempts: 2,
            lockout_seconds: 60,
            idle_timeout_seconds: 300,
            absolute_lifetime_seconds: 3_600,
        }
    }

    fn setup() -> (tempfile::TempDir, UserSessionStore, LoginService) {
        let directory = tempdir().unwrap();
        let store = UserSessionStore::open(directory.path()).unwrap();
        store
            .create_user(
                UserRecord::new(
                    "engineer-01",
                    "Engineer",
                    hash_password("correct horse battery staple").unwrap(),
                    100,
                )
                .unwrap(),
            )
            .unwrap();
        let dummy = hash_password("dummy verifier password material").unwrap();
        let service = LoginService::new(store.clone(), dummy, policy()).unwrap();
        (directory, store, service)
    }

    #[test]
    fn successful_login_creates_only_hashed_persistent_session() {
        let (_directory, store, service) = setup();
        let login = service
            .login("ENGINEER", "correct horse battery staple", 200)
            .unwrap();
        assert_eq!(login.user_id, "engineer-01");
        assert_eq!(
            store
                .session_by_token(login.session_token.expose(), 201)
                .unwrap()
                .validity_at(201),
            Ok(SessionValidity::Active)
        );
    }

    #[test]
    fn unknown_user_and_wrong_password_share_public_error() {
        let (_directory, _store, service) = setup();
        assert_eq!(
            service
                .login("missing-user", "some candidate password", 200)
                .unwrap_err(),
            LoginError::InvalidCredentials
        );
        assert_eq!(
            service
                .login("engineer", "incorrect horse battery staple", 200)
                .unwrap_err(),
            LoginError::InvalidCredentials
        );
    }

    #[test]
    fn repeated_failures_lock_account_even_if_correct_password_is_later_supplied() {
        let (_directory, store, service) = setup();
        assert!(matches!(
            service.login("engineer", "wrong password one", 200),
            Err(LoginError::InvalidCredentials)
        ));
        assert!(matches!(
            service.login("engineer", "wrong password two", 201),
            Err(LoginError::InvalidCredentials)
        ));
        let user = store.user_by_username("engineer").unwrap();
        assert_eq!(user.failed_login_count, 2);
        assert_eq!(user.locked_until_unix, Some(261));
        assert!(matches!(
            service.login("engineer", "correct horse battery staple", 202),
            Err(LoginError::InvalidCredentials)
        ));
    }

    #[test]
    fn expired_lockout_allows_correct_login_and_clears_failure_state() {
        let (_directory, store, service) = setup();
        service
            .login("engineer", "wrong password one", 200)
            .unwrap_err();
        service
            .login("engineer", "wrong password two", 201)
            .unwrap_err();
        let login = service
            .login("engineer", "correct horse battery staple", 262)
            .unwrap();
        assert_eq!(login.user_id, "engineer-01");
        let user = store.user_by_username("engineer").unwrap();
        assert_eq!(user.failed_login_count, 0);
        assert_eq!(user.locked_until_unix, None);
    }

    #[test]
    fn disabled_account_never_receives_a_session() {
        let (_directory, store, service) = setup();
        let mut user = store.user_by_username("engineer").unwrap();
        user.enabled = false;
        user.auth_epoch += 1;
        user.revision += 1;
        user.updated_at_unix = 201;
        store.replace_user(user, 1).unwrap();
        assert!(matches!(
            service.login("engineer", "correct horse battery staple", 202),
            Err(LoginError::InvalidCredentials)
        ));
    }

    #[test]
    fn invalid_policy_is_rejected() {
        let (_directory, store, _service) = setup();
        let dummy = hash_password("another dummy verifier password").unwrap();
        let invalid = LoginPolicy {
            idle_timeout_seconds: 4000,
            ..policy()
        };
        assert_eq!(
            LoginService::new(store, dummy, invalid).err(),
            Some(LoginError::InvalidConfiguration)
        );
    }
}

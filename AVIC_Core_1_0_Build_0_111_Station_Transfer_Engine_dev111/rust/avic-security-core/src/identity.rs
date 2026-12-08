//! Password policy and Argon2id credential hashing.
//!
//! The parameters follow the ratified AVIC credential policy
//! (Argon2id, t=3, m=65536 KiB, p=2). This module does not store users or create
//! sessions; persistence and lifecycle are separate migration steps.

use argon2::{
    password_hash::{PasswordHash, PasswordHasher as _, PasswordVerifier as _, SaltString},
    Algorithm, Argon2, Params, Version,
};
use rand_core::OsRng;
use std::{error::Error, fmt};

pub const PASSWORD_MIN_CHARS: usize = 12;
pub const PASSWORD_MAX_CHARS: usize = 1024;
pub const ARGON2_MEMORY_KIB: u32 = 65_536;
pub const ARGON2_TIME_COST: u32 = 3;
pub const ARGON2_PARALLELISM: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordPolicyError {
    TooShort,
    TooLong,
    MissingLowercase,
    MissingUppercase,
    MissingDigit,
}

impl fmt::Display for PasswordPolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::TooShort => "password must contain at least 12 characters",
            Self::TooLong => "password must contain no more than 1024 characters",
            Self::MissingLowercase => "password must contain a lowercase letter",
            Self::MissingUppercase => "password must contain an uppercase letter",
            Self::MissingDigit => "password must contain a digit",
        };
        f.write_str(message)
    }
}

impl Error for PasswordPolicyError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordHashError {
    Policy(PasswordPolicyError),
    HashingFailed,
    MalformedHash,
    UnsupportedAlgorithm,
    UnsafeParameters,
}

impl fmt::Display for PasswordHashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Policy(error) => write!(f, "{error}"),
            Self::HashingFailed => f.write_str("password hashing failed"),
            Self::MalformedHash => f.write_str("stored password hash is malformed"),
            Self::UnsupportedAlgorithm => f.write_str("stored password hash is not Argon2id v19"),
            Self::UnsafeParameters => {
                f.write_str("stored Argon2id parameters exceed the AVIC verification budget")
            }
        }
    }
}

impl Error for PasswordHashError {}

#[derive(Clone, PartialEq, Eq)]
pub struct PasswordHashRecord {
    encoded: String,
}

impl PasswordHashRecord {
    /// Import an existing PHC hash only when it uses Argon2id v=19.
    pub fn from_encoded(encoded: impl Into<String>) -> Result<Self, PasswordHashError> {
        let encoded = encoded.into();
        let parsed = PasswordHash::new(&encoded).map_err(|_| PasswordHashError::MalformedHash)?;
        if parsed.algorithm.as_str() != "argon2id" || parsed.version != Some(19) {
            return Err(PasswordHashError::UnsupportedAlgorithm);
        }
        let memory = parsed
            .params
            .get_decimal("m")
            .ok_or(PasswordHashError::MalformedHash)?;
        let time = parsed
            .params
            .get_decimal("t")
            .ok_or(PasswordHashError::MalformedHash)?;
        let parallelism = parsed
            .params
            .get_decimal("p")
            .ok_or(PasswordHashError::MalformedHash)?;
        if memory < 8 * parallelism
            || time == 0
            || parallelism == 0
            || memory > ARGON2_MEMORY_KIB
            || time > ARGON2_TIME_COST
            || parallelism > ARGON2_PARALLELISM
        {
            return Err(PasswordHashError::UnsafeParameters);
        }
        Ok(Self { encoded })
    }

    /// The encoded PHC string is suitable for durable storage; never log it.
    pub fn as_encoded(&self) -> &str {
        &self.encoded
    }

    pub fn verify(&self, password: &str) -> bool {
        let Ok(parsed) = PasswordHash::new(&self.encoded) else {
            return false;
        };
        argon2id_hasher()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    }

    /// True when the stored hash parameters are weaker or differ from the
    /// currently ratified AVIC profile. A successful login may then rehash.
    pub fn needs_rehash(&self) -> bool {
        let Ok(parsed) = PasswordHash::new(&self.encoded) else {
            return true;
        };
        parsed.algorithm.as_str() != "argon2id"
            || parsed.version != Some(19)
            || parsed.params.get_decimal("m") != Some(ARGON2_MEMORY_KIB)
            || parsed.params.get_decimal("t") != Some(ARGON2_TIME_COST)
            || parsed.params.get_decimal("p") != Some(ARGON2_PARALLELISM)
    }
}

pub fn validate_password_policy(password: &str) -> Result<(), PasswordPolicyError> {
    let count = password.chars().count();
    if count < PASSWORD_MIN_CHARS {
        return Err(PasswordPolicyError::TooShort);
    }
    if count > PASSWORD_MAX_CHARS {
        return Err(PasswordPolicyError::TooLong);
    }
    if !password.chars().any(char::is_lowercase) {
        return Err(PasswordPolicyError::MissingLowercase);
    }
    if !password.chars().any(char::is_uppercase) {
        return Err(PasswordPolicyError::MissingUppercase);
    }
    if !password.chars().any(char::is_numeric) {
        return Err(PasswordPolicyError::MissingDigit);
    }
    Ok(())
}

pub fn hash_password(password: &str) -> Result<PasswordHashRecord, PasswordHashError> {
    validate_password_policy(password).map_err(PasswordHashError::Policy)?;
    let salt = SaltString::generate(&mut OsRng);
    let encoded = argon2id_hasher()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| PasswordHashError::HashingFailed)?
        .to_string();
    PasswordHashRecord::from_encoded(encoded)
}

fn argon2id_hasher() -> Argon2<'static> {
    let params = Params::new(
        ARGON2_MEMORY_KIB,
        ARGON2_TIME_COST,
        ARGON2_PARALLELISM,
        None,
    )
    .expect("static AVIC Argon2id parameters are valid");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_with_avic_argon2id_profile_and_verifies_password() {
        let password = "IndustrialAVIC2026";
        let record = hash_password(password).unwrap();
        assert!(record
            .as_encoded()
            .starts_with("$argon2id$v=19$m=65536,t=3,p=2$"));
        assert!(!record.needs_rehash());
        assert!(record.verify(password));
        assert!(!record.verify("IndustrialAVIC2027"));
    }

    #[test]
    fn enforces_avic_password_policy() {
        assert_eq!(
            validate_password_policy("Short1A"),
            Err(PasswordPolicyError::TooShort)
        );
        assert_eq!(
            validate_password_policy("alllowercase123"),
            Err(PasswordPolicyError::MissingUppercase)
        );
        assert_eq!(
            validate_password_policy("ALLUPPERCASE123"),
            Err(PasswordPolicyError::MissingLowercase)
        );
        assert_eq!(
            validate_password_policy("NoDigitsHereABC"),
            Err(PasswordPolicyError::MissingDigit)
        );
        assert!(validate_password_policy("CorrectHorseBattery9").is_ok());
    }

    #[test]
    fn rejects_non_argon2id_phc_hashes() {
        let params = Params::new(4_096, 3, 1, None).unwrap();
        let hasher = Argon2::new(Algorithm::Argon2i, Version::V0x13, params);
        let salt = SaltString::generate(&mut OsRng);
        let encoded = hasher
            .hash_password(b"CorrectHorseBattery9", &salt)
            .unwrap()
            .to_string();

        assert!(matches!(
            PasswordHashRecord::from_encoded(encoded),
            Err(PasswordHashError::UnsupportedAlgorithm)
        ));
    }

    #[test]
    fn rejects_argon2_parameters_above_verification_budget() {
        let record = hash_password("IndustrialAVIC2026").unwrap();
        let excessive_memory = record.as_encoded().replace("m=65536", "m=131072");
        assert!(matches!(
            PasswordHashRecord::from_encoded(excessive_memory),
            Err(PasswordHashError::UnsafeParameters)
        ));
    }

    #[test]
    fn malformed_hash_fails_closed() {
        assert!(matches!(
            PasswordHashRecord::from_encoded("not-a-phc-hash"),
            Err(PasswordHashError::MalformedHash)
        ));
    }
}

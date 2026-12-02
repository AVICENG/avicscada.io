//! One-shot, bounded challenge/replay admission for protected credential batches.
//!
//! Issue a ticket only after Linux/Windows OS peer attestation. Consume the
//! decoded batch before any provider mutation. Pending challenges expire;
//! consumed transaction IDs are never evicted during this Runtime lifetime.

use crate::credential_bootstrap_protocol::{
    BootstrapExpectedScope, DecodedCredentialBootstrapBatch,
};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

const MAX_PENDING_CHALLENGES: usize = 1024;
const MAX_CONSUMED_TRANSACTIONS: usize = 4096;
const MAX_CHALLENGE_TTL: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BootstrapChallengeTicket {
    pub transaction_id: [u8; 16],
    pub challenge: [u8; 32],
    pub supervisor_epoch: u64,
    pub artifact_generation: u64,
}

impl std::fmt::Debug for BootstrapChallengeTicket {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BootstrapChallengeTicket")
            .field("transaction_id", &self.transaction_id)
            .field("challenge", &"[REDACTED]")
            .field("supervisor_epoch", &self.supervisor_epoch)
            .field("artifact_generation", &self.artifact_generation)
            .finish()
    }
}

struct PendingChallenge {
    challenge: [u8; 32],
    expected_scope: BootstrapExpectedScope,
    expires_at: Instant,
}

#[derive(Default)]
struct ChallengeState {
    pending: BTreeMap<[u8; 16], PendingChallenge>,
    consumed: BTreeSet<[u8; 16]>,
}

/// In-memory one-shot transaction authority. A Runtime restart discards all
/// pending tickets; because challenges are random and never caller-selected,
/// old payloads cannot be admitted without a newly issued matching ticket.
pub struct BootstrapChallengeManager {
    state: Mutex<ChallengeState>,
}

impl Default for BootstrapChallengeManager {
    fn default() -> Self {
        Self::new()
    }
}

impl BootstrapChallengeManager {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(ChallengeState::default()),
        }
    }

    /// Issue a CSPRNG transaction/challenge pair for one trusted deployment
    /// scope. Call only after OS peer attestation on the bootstrap connection.
    pub fn issue(
        &self,
        expected_scope: BootstrapExpectedScope,
        ttl: Duration,
    ) -> io::Result<BootstrapChallengeTicket> {
        self.issue_at(expected_scope, Instant::now(), ttl)
    }

    fn issue_at(
        &self,
        expected_scope: BootstrapExpectedScope,
        now: Instant,
        ttl: Duration,
    ) -> io::Result<BootstrapChallengeTicket> {
        expected_scope.validate()?;
        if ttl.is_zero() || ttl > MAX_CHALLENGE_TTL {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bootstrap challenge TTL must be in 1ms..=30s",
            ));
        }
        let expires_at = now.checked_add(ttl).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "bootstrap challenge deadline overflow")
        })?;
        let mut state = self.state.lock().map_err(|_| {
            io::Error::other("bootstrap challenge state is poisoned")
        })?;
        state.pending.retain(|_, pending| pending.expires_at > now);
        if state.pending.len() >= MAX_PENDING_CHALLENGES
            || state.consumed.len() >= MAX_CONSUMED_TRANSACTIONS
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "bootstrap challenge capacity reached; refusing new provision transaction",
            ));
        }

        for _ in 0..8 {
            let mut random = [0u8; 48];
            getrandom::getrandom(&mut random).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::Other,
                    "bootstrap challenge CSPRNG unavailable",
                )
            })?;
            let transaction_id: [u8; 16] = random[..16].try_into().expect("fixed-width slice");
            let challenge: [u8; 32] = random[16..].try_into().expect("fixed-width slice");
            if transaction_id.iter().all(|byte| *byte == 0)
                || challenge.iter().all(|byte| *byte == 0)
                || state.pending.contains_key(&transaction_id)
                || state.consumed.contains(&transaction_id)
            {
                continue;
            }
            state.pending.insert(
                transaction_id,
                PendingChallenge {
                    challenge,
                    expected_scope: expected_scope.clone(),
                    expires_at,
                },
            );
            return Ok(BootstrapChallengeTicket {
                transaction_id,
                challenge,
                supervisor_epoch: expected_scope.supervisor_epoch,
                artifact_generation: expected_scope.generation,
            });
        }
        Err(io::Error::new(
            io::ErrorKind::Other,
            "bootstrap challenge CSPRNG did not produce a unique transaction",
        ))
    }

    /// Consume a previously decoded batch exactly once. Scope and challenge
    /// checks happen before the transaction is marked consumed. On success,
    /// the caller may proceed to the separately synchronized atomic apply.
    pub fn consume(
        &self,
        batch: DecodedCredentialBootstrapBatch,
    ) -> io::Result<DecodedCredentialBootstrapBatch> {
        self.consume_at(batch, Instant::now())
    }

    fn consume_at(
        &self,
        batch: DecodedCredentialBootstrapBatch,
        now: Instant,
    ) -> io::Result<DecodedCredentialBootstrapBatch> {
        let mut state = self.state.lock().map_err(|_| {
            io::Error::other("bootstrap challenge state is poisoned")
        })?;
        if state.consumed.contains(&batch.transaction_id) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential bootstrap transaction was already consumed",
            ));
        }
        let Some(pending) = state.pending.get(&batch.transaction_id) else {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential bootstrap transaction is unknown",
            ));
        };
        if now >= pending.expires_at {
            state.pending.remove(&batch.transaction_id);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "credential bootstrap challenge expired",
            ));
        }

        let challenge_matches = bool::from(pending.challenge.ct_eq(&batch.challenge));
        let scope = &pending.expected_scope;
        let scope_matches = batch.supervisor_epoch == scope.supervisor_epoch
            && batch.artifact_generation == scope.generation
            && !batch.credentials.is_empty()
            && batch.credentials.iter().all(|credential| {
                let context = &credential.context_template;
                context.station_id == scope.station_id
                    && context.artifact_id == scope.artifact_id
                    && context.generation == scope.generation
                    && context.epoch == 0
            });
        if !challenge_matches || !scope_matches {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "credential bootstrap challenge or trusted scope mismatch",
            ));
        }
        if state.consumed.len() >= MAX_CONSUMED_TRANSACTIONS {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "bootstrap replay ledger is full; refusing provision transaction",
            ));
        }

        state.pending.remove(&batch.transaction_id);
        state.consumed.insert(batch.transaction_id);
        Ok(batch)
    }

    pub fn pending_count(&self) -> io::Result<usize> {
        self.state
            .lock()
            .map(|state| state.pending.len())
            .map_err(|_| io::Error::other("bootstrap challenge state is poisoned"))
    }

    pub fn consumed_count(&self) -> io::Result<usize> {
        self.state
            .lock()
            .map(|state| state.consumed.len())
            .map_err(|_| io::Error::other("bootstrap challenge state is poisoned"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credential_bootstrap_protocol::DecodedCredentialBootstrapBatch;
    use crate::session_auth::SessionContext;
    use crate::station_control_handshake::ProvisionedStationControlCredential;

    fn scope() -> BootstrapExpectedScope {
        BootstrapExpectedScope {
            station_id: "station-a".to_owned(),
            artifact_id: "artifact-a".to_owned(),
            generation: 19,
            supervisor_epoch: 7,
        }
    }

    fn batch(ticket: BootstrapChallengeTicket) -> DecodedCredentialBootstrapBatch {
        let context = SessionContext {
            station_id: "station-a".to_owned(),
            worker_id: "worker-a".to_owned(),
            driver_instance_id: "driver-a".to_owned(),
            artifact_id: "artifact-a".to_owned(),
            generation: 19,
            epoch: 0,
            session_id: "session-a".to_owned(),
            control_revision: 1,
            protocol_version: 1,
        };
        let credential = ProvisionedStationControlCredential::new(
            "key-a".to_owned(),
            context,
            [0x33; 32],
            vec![0x44; 32],
        )
        .unwrap();
        DecodedCredentialBootstrapBatch {
            transaction_id: ticket.transaction_id,
            challenge: ticket.challenge,
            supervisor_epoch: ticket.supervisor_epoch,
            artifact_generation: ticket.artifact_generation,
            credentials: vec![credential],
        }
    }

    #[test]
    fn challenge_is_consumed_once_and_scope_is_bound() {
        let manager = BootstrapChallengeManager::new();
        let now = Instant::now();
        let ticket = manager
            .issue_at(scope(), now, Duration::from_secs(5))
            .unwrap();
        let accepted = manager.consume_at(batch(ticket), now).unwrap();
        assert_eq!(accepted.transaction_id, ticket.transaction_id);
        assert_eq!(manager.pending_count().unwrap(), 0);
        assert_eq!(manager.consumed_count().unwrap(), 1);
        assert_eq!(
            manager.consume_at(batch(ticket), now).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn rejects_wrong_challenge_without_consuming_valid_ticket() {
        let manager = BootstrapChallengeManager::new();
        let now = Instant::now();
        let ticket = manager
            .issue_at(scope(), now, Duration::from_secs(5))
            .unwrap();
        let mut invalid_batch = batch(ticket);
        invalid_batch.challenge[0] ^= 0x80;
        assert_eq!(
            manager.consume_at(invalid_batch, now).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(manager.pending_count().unwrap(), 1);
        assert_eq!(
            manager.consume_at(batch(ticket), now).unwrap().transaction_id,
            ticket.transaction_id
        );
    }

    #[test]
    fn expired_challenge_is_removed_and_cannot_be_replayed() {
        let manager = BootstrapChallengeManager::new();
        let now = Instant::now();
        let ticket = manager
            .issue_at(scope(), now, Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            manager
                .consume_at(batch(ticket), now + Duration::from_secs(1))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(manager.pending_count().unwrap(), 0);
        assert_eq!(
            manager.consume_at(batch(ticket), now).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn rejects_invalid_ttl_and_scope() {
        let manager = BootstrapChallengeManager::new();
        let now = Instant::now();
        assert!(manager
            .issue(scope(), Duration::ZERO)
            .is_err());
        assert!(manager
            .issue(scope(), Duration::from_secs(31))
            .is_err());
        let mut invalid_scope = scope();
        invalid_scope.supervisor_epoch = 0;
        assert!(manager
            .issue(invalid_scope, Duration::from_secs(1))
            .is_err());
    }
}

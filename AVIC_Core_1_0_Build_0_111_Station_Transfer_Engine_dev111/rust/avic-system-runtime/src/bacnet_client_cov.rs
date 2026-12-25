//! Bounded Station-owned lifecycle for outbound BACnet client COV subscriptions.
//! BACnet APDU encoding/TSM remains in the pinned C Worker stack.
use serde::{Deserialize, Serialize};

const COV_RETRY_BACKOFF_MS: u64 = 5_000;
use std::collections::BTreeMap;

// BACnet Stack's Send_COV_Subscribe_Address returns invoke ID 0 when it
// cannot allocate/send a transaction. Reserve zero as the failure sentinel.
pub const MAX_SUBSCRIPTIONS: usize = 255;
pub const MIN_LIFETIME_SECONDS: u32 = 300;
pub const MAX_LIFETIME_SECONDS: u32 = 86_400;
pub const REQUEST_TIMEOUT_MS: u64 = 10_000;

/// BACnet REAL COV threshold stored as IEEE-754 bits. The WAL serializes
/// this lossless bit representation; Host IPC converts it back to a JSON REAL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CovIncrement(u32);

impl CovIncrement {
    pub fn new(value: f32) -> Result<Self, CovError> {
        if !value.is_finite() || value < 0.0 {
            return Err(CovError::InvalidCovIncrement);
        }
        Ok(Self(value.to_bits()))
    }

    pub fn value(self) -> f32 {
        f32::from_bits(self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CovKey {
    /// Exact Host DriverInstance owning this remote BACnet device.
    pub driver_instance_id: String,
    pub device_instance: u32,
    pub object_type: u16,
    pub object_instance: u32,
    pub process_identifier: u32,
    pub property_identifier: Option<u32>,
    pub array_index: Option<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CovOperation {
    Subscribe,
    Renew,
    Unsubscribe,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CovState {
    PendingSubscribe,
    Active,
    PendingRenew,
    PendingUnsubscribe,
    Failed,
}
#[derive(Clone, Debug, PartialEq, Eq)]
/// Station-local correlation token. The C Worker allocates a separate, nonzero BACnet TSM invoke ID.
pub struct CovCommand {
    pub request_id: u8,
    pub operation: CovOperation,
    pub key: CovKey,
    pub confirmed: bool,
    pub lifetime_seconds: u32,
    pub cov_increment: Option<CovIncrement>,
    pub station_generation: u64,
    pub worker_epoch: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CovSnapshot {
    pub key: CovKey,
    pub confirmed: bool,
    pub lifetime_seconds: u32,
    pub cov_increment: Option<CovIncrement>,
    pub state: CovState,
    pub expires_at_ms: Option<u64>,
    pub renew_at_ms: Option<u64>,
    pub last_error: Option<String>,
    pub failed_operation: Option<CovOperation>,
    pub station_generation: u64,
    pub worker_epoch: u64,
}
/// Durable intent only: no transient Station request ID, BACnet invoke ID,
/// timeout, generation, or Worker epoch is persisted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CovDesiredSubscription {
    pub key: CovKey,
    pub confirmed: bool,
    pub lifetime_seconds: u32,
    /// Optional BACnet REAL threshold; absent in old WAL records means default behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cov_increment: Option<CovIncrement>,
    /// True means Station requested cancellation; recovery must unsubscribe.
    pub unsubscribe_requested: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CovError {
    InvalidDriverInstance,
    DriverMismatch,
    InvalidDevice,
    InvalidObjectType,
    InvalidObjectInstance,
    InvalidProcess,
    InvalidPropertyReference,
    InvalidLifetime,
    InvalidCovIncrement,
    InvalidFence,
    Capacity,
    AlreadyExists,
    OperationPending,
    NotFound,
    NoRequestIds,
    UnknownRequestId,
    StaleFence,
    OperationSuperseded,
    InvalidErrorText,
    ConfigurationMismatch,
    Persistence,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pending {
    key: CovKey,
    operation: CovOperation,
    generation: u64,
    epoch: u64,
    deadline_ms: u64,
}
#[derive(Clone, Debug)]
pub struct CovRegistry {
    subscriptions: BTreeMap<CovKey, CovSnapshot>,
    pending: BTreeMap<u8, Pending>,
    // Retry deadlines are process-local scheduling state; durable desired intent
    // remains in the separate Station WAL and is replayed under a fresh fence.
    retry_after_ms: BTreeMap<CovKey, u64>,
    next_request_id: u8,
}
impl Default for CovRegistry {
    fn default() -> Self {
        Self {
            subscriptions: BTreeMap::new(),
            pending: BTreeMap::new(),
            retry_after_ms: BTreeMap::new(),
            next_request_id: 1,
        }
    }
}
impl CovRegistry {
    fn validate_key(k: &CovKey) -> Result<(), CovError> {
        if k.driver_instance_id.trim().is_empty() || k.driver_instance_id.len() > 128 {
            return Err(CovError::InvalidDriverInstance);
        }
        if k.device_instance > 4_194_302 {
            return Err(CovError::InvalidDevice);
        }
        if k.object_type > 1023 {
            return Err(CovError::InvalidObjectType);
        }
        if k.object_instance > 4_194_303 {
            return Err(CovError::InvalidObjectInstance);
        }
        if k.array_index.is_some() && k.property_identifier.is_none() {
            return Err(CovError::InvalidPropertyReference);
        }
        Ok(())
    }
    fn begin(
        &mut self,
        key: &CovKey,
        op: CovOperation,
        now: u64,
        generation: u64,
        epoch: u64,
    ) -> Result<u8, CovError> {
        if generation == 0 || epoch == 0 {
            return Err(CovError::InvalidFence);
        }
        // Invoke ID zero is reserved by the pinned C stack API as its
        // "not sent / no TSM slot" return value. Never allocate it in Rust.
        for _ in 0..u8::MAX {
            let id = self.next_request_id;
            self.next_request_id = if id == u8::MAX { 1 } else { id + 1 };
            if id != 0 && !self.pending.contains_key(&id) {
                self.pending.insert(
                    id,
                    Pending {
                        key: key.clone(),
                        operation: op,
                        generation,
                        epoch,
                        deadline_ms: now.saturating_add(REQUEST_TIMEOUT_MS),
                    },
                );
                return Ok(id);
            }
        }
        Err(CovError::NoRequestIds)
    }
    pub fn subscribe(
        &mut self,
        key: CovKey,
        confirmed: bool,
        lifetime: u32,
        now: u64,
        generation: u64,
        epoch: u64,
    ) -> Result<CovCommand, CovError> {
        self.subscribe_with_increment(key, confirmed, lifetime, None, now, generation, epoch)
    }

    // Keep the full COV identity and fencing tuple explicit at this Station boundary.
    #[allow(clippy::too_many_arguments)]
    pub fn subscribe_with_increment(
        &mut self,
        key: CovKey,
        confirmed: bool,
        lifetime: u32,
        cov_increment: Option<CovIncrement>,
        now: u64,
        generation: u64,
        epoch: u64,
    ) -> Result<CovCommand, CovError> {
        Self::validate_key(&key)?;
        if lifetime > MAX_LIFETIME_SECONDS {
            return Err(CovError::InvalidLifetime);
        }
        // Niagara BBacnetDevice.subscribeCov clamps requested lifetimes to
        // at least 300 seconds. Keep Station deadlines and wire lifetime aligned.
        let lifetime = lifetime.max(MIN_LIFETIME_SECONDS);
        if cov_increment.is_some() && key.property_identifier.is_none() {
            return Err(CovError::InvalidCovIncrement);
        }
        if self.subscriptions.contains_key(&key) {
            return Err(CovError::AlreadyExists);
        }
        if self.subscriptions.len() >= MAX_SUBSCRIPTIONS {
            return Err(CovError::Capacity);
        }
        let id = self.begin(&key, CovOperation::Subscribe, now, generation, epoch)?;
        self.subscriptions.insert(
            key.clone(),
            CovSnapshot {
                key: key.clone(),
                confirmed,
                lifetime_seconds: lifetime,
                cov_increment,
                state: CovState::PendingSubscribe,
                expires_at_ms: None,
                renew_at_ms: None,
                last_error: None,
                failed_operation: None,
                station_generation: generation,
                worker_epoch: epoch,
            },
        );
        Ok(CovCommand {
            request_id: id,
            operation: CovOperation::Subscribe,
            key,
            confirmed,
            lifetime_seconds: lifetime,
            cov_increment,
            station_generation: generation,
            worker_epoch: epoch,
        })
    }
    /// Renew an existing active subscription without creating a second desired entry.
    /// The confirmed-notification mode is immutable for an explicit renewal request.
    pub fn renew(
        &mut self,
        key: &CovKey,
        confirmed: bool,
        lifetime: u32,
        now: u64,
        generation: u64,
        epoch: u64,
    ) -> Result<CovCommand, CovError> {
        Self::validate_key(key)?;
        if lifetime > MAX_LIFETIME_SECONDS {
            return Err(CovError::InvalidLifetime);
        }
        let lifetime = lifetime.max(MIN_LIFETIME_SECONDS);
        if self.pending.values().any(|pending| &pending.key == key) {
            return Err(CovError::OperationPending);
        }
        let snapshot = self
            .subscriptions
            .get(key)
            .cloned()
            .ok_or(CovError::NotFound)?;
        if snapshot.state != CovState::Active {
            return Err(CovError::OperationPending);
        }
        if snapshot.confirmed != confirmed {
            return Err(CovError::ConfigurationMismatch);
        }
        let id = self.begin(key, CovOperation::Renew, now, generation, epoch)?;
        let entry = self.subscriptions.get_mut(key).ok_or(CovError::NotFound)?;
        entry.state = CovState::PendingRenew;
        entry.lifetime_seconds = lifetime;
        entry.station_generation = generation;
        entry.worker_epoch = epoch;
        entry.last_error = None;
        entry.failed_operation = None;
        self.retry_after_ms.remove(key);
        Ok(CovCommand {
            request_id: id,
            operation: CovOperation::Renew,
            key: key.clone(),
            confirmed,
            lifetime_seconds: lifetime,
            cov_increment: snapshot.cov_increment,
            station_generation: generation,
            worker_epoch: epoch,
        })
    }
    pub fn unsubscribe(
        &mut self,
        key: &CovKey,
        now: u64,
        generation: u64,
        epoch: u64,
    ) -> Result<CovCommand, CovError> {
        // A cancellation must be admissible while Subscribe/Renew is still
        // awaiting its ACK. BACnet does not provide a local "withdraw APDU"
        // primitive: issue Unsubscribe with a fresh request ID and let the
        // state machine retire any older response without resurrecting intent.
        // Only a second in-flight Unsubscribe is a duplicate operation.
        if self
            .pending
            .values()
            .any(|pending| &pending.key == key && pending.operation == CovOperation::Unsubscribe)
        {
            return Err(CovError::OperationPending);
        }
        let s = self
            .subscriptions
            .get(key)
            .cloned()
            .ok_or(CovError::NotFound)?;
        let id = self.begin(key, CovOperation::Unsubscribe, now, generation, epoch)?;
        let entry = self.subscriptions.get_mut(key).ok_or(CovError::NotFound)?;
        entry.state = CovState::PendingUnsubscribe;
        entry.station_generation = generation;
        entry.worker_epoch = epoch;
        Ok(CovCommand {
            request_id: id,
            operation: CovOperation::Unsubscribe,
            key: key.clone(),
            confirmed: s.confirmed,
            lifetime_seconds: 0,
            cov_increment: None,
            station_generation: generation,
            worker_epoch: epoch,
        })
    }
    /// SimpleACK completion; Station request ID and both fencing values must match.
    pub fn acknowledge(
        &mut self,
        driver_instance_id: &str,
        id: u8,
        now: u64,
        generation: u64,
        epoch: u64,
    ) -> Result<(), CovError> {
        let p = self
            .pending
            .get(&id)
            .cloned()
            .ok_or(CovError::UnknownRequestId)?;
        if p.key.driver_instance_id != driver_instance_id {
            return Err(CovError::DriverMismatch);
        }
        if p.generation != generation || p.epoch != epoch {
            return Err(CovError::StaleFence);
        }
        let snapshot = self.subscriptions.get(&p.key).ok_or(CovError::NotFound)?;
        if snapshot.station_generation != generation || snapshot.worker_epoch != epoch {
            return Err(CovError::StaleFence);
        }
        let expected_state = match p.operation {
            CovOperation::Subscribe => CovState::PendingSubscribe,
            CovOperation::Renew => CovState::PendingRenew,
            CovOperation::Unsubscribe => CovState::PendingUnsubscribe,
        };
        if snapshot.state != expected_state {
            // A later operation for the same key superseded this response. Consume
            // the old invoke ID, but never let its ACK overwrite the newer intent.
            self.pending.remove(&id);
            return Err(CovError::OperationSuperseded);
        }
        self.pending.remove(&id);
        if p.operation == CovOperation::Unsubscribe {
            // The cancellation is the terminal operation for this key. Drop any
            // older in-flight invoke IDs so a late ACK cannot resurrect the entry
            // or leave an orphaned pending transaction behind.
            self.pending.retain(|_, pending| pending.key != p.key);
            self.subscriptions.remove(&p.key);
            return Ok(());
        }
        let s = self
            .subscriptions
            .get_mut(&p.key)
            .ok_or(CovError::NotFound)?;
        s.state = CovState::Active;
        s.last_error = None;
        s.failed_operation = None;
        if s.lifetime_seconds == 0 {
            s.expires_at_ms = None;
            s.renew_at_ms = None;
        } else {
            let ms = u64::from(s.lifetime_seconds).saturating_mul(1000);
            s.expires_at_ms = Some(now.saturating_add(ms));
            s.renew_at_ms = Some(now.saturating_add(ms.saturating_mul(4) / 5));
        }
        Ok(())
    }
    /// Error, Reject, Abort and timeout share one bounded failure path.
    pub fn fail(
        &mut self,
        driver_instance_id: &str,
        id: u8,
        reason: &str,
        generation: u64,
        epoch: u64,
    ) -> Result<(), CovError> {
        if reason.trim().is_empty() || reason.len() > 160 {
            return Err(CovError::InvalidErrorText);
        }
        let p = self
            .pending
            .get(&id)
            .cloned()
            .ok_or(CovError::UnknownRequestId)?;
        if p.key.driver_instance_id != driver_instance_id {
            return Err(CovError::DriverMismatch);
        }
        if p.generation != generation || p.epoch != epoch {
            return Err(CovError::StaleFence);
        }
        let snapshot = self.subscriptions.get(&p.key).ok_or(CovError::NotFound)?;
        if snapshot.station_generation != generation || snapshot.worker_epoch != epoch {
            return Err(CovError::StaleFence);
        }
        let expected_state = match p.operation {
            CovOperation::Subscribe => CovState::PendingSubscribe,
            CovOperation::Renew => CovState::PendingRenew,
            CovOperation::Unsubscribe => CovState::PendingUnsubscribe,
        };
        if snapshot.state != expected_state {
            // A timeout from an older operation must not replace a newer intent.
            self.pending.remove(&id);
            return Err(CovError::OperationSuperseded);
        }
        self.pending.remove(&id);
        let s = self
            .subscriptions
            .get_mut(&p.key)
            .ok_or(CovError::NotFound)?;
        s.state = CovState::Failed;
        s.last_error = Some(reason.to_owned());
        s.failed_operation = Some(p.operation);
        // A protocol Error/Reject/Abort is an observed response, not a
        // timeout. Permit an explicit retry immediately; timeout handling in
        // tick() applies the backoff from the actual expiry instant.
        self.retry_after_ms.insert(p.key, 0);
        Ok(())
    }
    /// Retry the exact failed operation. In particular, a failed Unsubscribe is
    /// retried as Unsubscribe (the remote subscription may still be active),
    /// while a failed Renew is retried as Renew rather than creating a duplicate.
    pub fn retry_failed(
        &mut self,
        key: &CovKey,
        now: u64,
        generation: u64,
        epoch: u64,
    ) -> Result<CovCommand, CovError> {
        if self.pending.values().any(|pending| &pending.key == key) {
            return Err(CovError::OperationPending);
        }
        let s = self
            .subscriptions
            .get(key)
            .cloned()
            .ok_or(CovError::NotFound)?;
        if s.state != CovState::Failed {
            return Err(CovError::AlreadyExists);
        }
        if self
            .retry_after_ms
            .get(key)
            .is_some_and(|retry_at| *retry_at > now)
        {
            return Err(CovError::OperationPending);
        }
        let operation = s.failed_operation.ok_or(CovError::NotFound)?;
        let id = self.begin(key, operation, now, generation, epoch)?;
        let entry = self.subscriptions.get_mut(key).ok_or(CovError::NotFound)?;
        entry.state = match operation {
            CovOperation::Subscribe => CovState::PendingSubscribe,
            CovOperation::Renew => CovState::PendingRenew,
            CovOperation::Unsubscribe => CovState::PendingUnsubscribe,
        };
        entry.station_generation = generation;
        entry.worker_epoch = epoch;
        entry.last_error = None;
        entry.failed_operation = None;
        Ok(CovCommand {
            request_id: id,
            operation,
            key: key.clone(),
            confirmed: s.confirmed,
            lifetime_seconds: if operation == CovOperation::Unsubscribe {
                0
            } else {
                s.lifetime_seconds
            },
            cov_increment: if operation == CovOperation::Unsubscribe {
                None
            } else {
                s.cov_increment
            },
            station_generation: generation,
            worker_epoch: epoch,
        })
    }
    pub fn tick(
        &mut self,
        driver_instance_id: &str,
        now: u64,
        generation: u64,
        epoch: u64,
    ) -> Vec<CovCommand> {
        let expired: Vec<(u8, u64, u64)> = self
            .pending
            .iter()
            .filter_map(|(id, p)| {
                (p.key.driver_instance_id == driver_instance_id && p.deadline_ms <= now)
                    .then_some((*id, p.generation, p.epoch))
            })
            .collect();
        // Expire against the request's own fence so stale pending IDs are released;
        // fail() updates a snapshot only if it still carries that same fence.
        for (id, request_generation, request_epoch) in expired {
            // A request from an older Station/worker fence can no longer complete.
            // Retire its invoke ID at timeout, but do not mutate the newer snapshot.
            let snapshot_is_current = self.pending.get(&id).is_some_and(|pending| {
                self.subscriptions
                    .get(&pending.key)
                    .is_some_and(|snapshot| {
                        snapshot.station_generation == request_generation
                            && snapshot.worker_epoch == request_epoch
                    })
            });
            if !snapshot_is_current {
                self.pending.remove(&id);
                continue;
            }
            if self.fail(
                driver_instance_id,
                id,
                "request_timeout",
                request_generation,
                request_epoch,
            ).is_ok() {
                if let Some(pending) = self.subscriptions.keys().find(|key| {
                    self.subscriptions.get(*key).is_some_and(|snapshot| {
                        snapshot.state == CovState::Failed
                            && snapshot.station_generation == request_generation
                            && snapshot.worker_epoch == request_epoch
                    })
                }).cloned() {
                    self.retry_after_ms.insert(
                        pending,
                        now.saturating_add(COV_RETRY_BACKOFF_MS),
                    );
                }
            }
        }
        let due: Vec<CovKey> = self
            .subscriptions
            .values()
            .filter(|s| {
                s.key.driver_instance_id == driver_instance_id
                    && s.state == CovState::Active
                    && s.station_generation == generation
                    && s.worker_epoch == epoch
                    && s.renew_at_ms.is_some_and(|t| t <= now)
            })
            .map(|s| s.key.clone())
            .collect();
        let mut out = Vec::with_capacity(due.len());
        for key in due {
            let Some(s) = self.subscriptions.get(&key).cloned() else {
                continue;
            };
            let Ok(id) = self.begin(&key, CovOperation::Renew, now, generation, epoch) else {
                continue;
            };
            if let Some(entry) = self.subscriptions.get_mut(&key) {
                entry.state = CovState::PendingRenew;
            }
            out.push(CovCommand {
                request_id: id,
                operation: CovOperation::Renew,
                key,
                confirmed: s.confirmed,
                lifetime_seconds: s.lifetime_seconds,
                cov_increment: s.cov_increment,
                station_generation: generation,
                worker_epoch: epoch,
            });
        }
        let retry_keys: Vec<CovKey> = self
            .subscriptions
            .values()
            .filter(|snapshot| {
                snapshot.key.driver_instance_id == driver_instance_id
                    && snapshot.state == CovState::Failed
                    && self
                        .retry_after_ms
                        .get(&snapshot.key)
                        .is_some_and(|retry_at| *retry_at <= now)
            })
            .map(|snapshot| snapshot.key.clone())
            .collect();
        for key in retry_keys {
            if let Ok(command) = self.retry_failed(&key, now, generation, epoch) {
                out.push(command);
            }
        }
        out
    }
    /// Re-subscribe desired entries after restart; old pending invoke IDs are discarded.
    pub fn worker_restarted(
        &mut self,
        driver_instance_id: &str,
        now: u64,
        generation: u64,
        epoch: u64,
    ) -> Result<Vec<CovCommand>, CovError> {
        if generation == 0 || epoch == 0 {
            return Err(CovError::InvalidFence);
        }
        let keys: Vec<CovKey> = self
            .subscriptions
            .keys()
            .filter(|key| key.driver_instance_id == driver_instance_id)
            .cloned()
            .collect();
        // Supervisor lifecycle notifications may be delivered more than once.
        // A repeated notification for the already-current fence is a no-op:
        // keep live request IDs and avoid duplicate network transactions.
        if !keys.is_empty()
            && keys.iter().all(|key| {
                self.subscriptions.get(key).is_some_and(|subscription| {
                    subscription.station_generation == generation
                        && subscription.worker_epoch == epoch
                        && subscription.state != CovState::Failed
                })
            })
        {
            return Ok(Vec::new());
        }
        self.pending
            .retain(|_, pending| pending.key.driver_instance_id != driver_instance_id);
        for key in &keys {
            self.retry_after_ms.remove(key);
        }
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            let s = self
                .subscriptions
                .get(&key)
                .cloned()
                .ok_or(CovError::NotFound)?;
            // A pending/failed cancellation is durable desired state too: after a
            // worker restart, retry the network cancellation instead of resurrecting
            // a subscription the Station has already asked to remove.
            let operation = if s.state == CovState::PendingUnsubscribe
                || (s.state == CovState::Failed
                    && s.failed_operation == Some(CovOperation::Unsubscribe))
            {
                CovOperation::Unsubscribe
            } else {
                CovOperation::Subscribe
            };
            let id = self.begin(&key, operation, now, generation, epoch)?;
            let entry = self.subscriptions.get_mut(&key).ok_or(CovError::NotFound)?;
            entry.state = if operation == CovOperation::Unsubscribe {
                CovState::PendingUnsubscribe
            } else {
                CovState::PendingSubscribe
            };
            entry.expires_at_ms = None;
            entry.renew_at_ms = None;
            entry.station_generation = generation;
            entry.worker_epoch = epoch;
            entry.last_error = None;
            entry.failed_operation = None;
            out.push(CovCommand {
                request_id: id,
                operation,
                key,
                confirmed: s.confirmed,
                lifetime_seconds: if operation == CovOperation::Unsubscribe {
                    0
                } else {
                    s.lifetime_seconds
                },
                cov_increment: if operation == CovOperation::Unsubscribe {
                    None
                } else {
                    s.cov_increment
                },
                station_generation: generation,
                worker_epoch: epoch,
            });
        }
        Ok(out)
    }
    /// Export only the durable intent. Runtime correlations and fences are
    /// deliberately excluded so they cannot be replayed across process epochs.
    pub fn desired_subscriptions(&self) -> Vec<CovDesiredSubscription> {
        self.subscriptions
            .values()
            .map(|snapshot| CovDesiredSubscription {
                key: snapshot.key.clone(),
                confirmed: snapshot.confirmed,
                lifetime_seconds: snapshot.lifetime_seconds,
                cov_increment: snapshot.cov_increment,
                unsubscribe_requested: snapshot.state == CovState::PendingUnsubscribe
                    || (snapshot.state == CovState::Failed
                        && snapshot.failed_operation == Some(CovOperation::Unsubscribe)),
            })
            .collect()
    }

    /// Restore durable intent into an empty registry. Every restored entry is
    /// marked failed/pending-reconciliation; callers must obtain a fresh trusted
    /// Worker binding and call worker_restarted before sending any command.
    pub fn restore_desired(
        &mut self,
        desired: Vec<CovDesiredSubscription>,
    ) -> Result<(), CovError> {
        if !self.subscriptions.is_empty() || !self.pending.is_empty() {
            return Err(CovError::AlreadyExists);
        }
        if desired.len() > MAX_SUBSCRIPTIONS {
            return Err(CovError::Capacity);
        }
        for item in &desired {
            Self::validate_key(&item.key)?;
            if item.lifetime_seconds > MAX_LIFETIME_SECONDS {
                return Err(CovError::InvalidLifetime);
            }
            if item
                .cov_increment
                .is_some_and(|value| !value.value().is_finite() || value.value() < 0.0)
            {
                return Err(CovError::InvalidCovIncrement);
            }
        }
        let mut restored = BTreeMap::new();
        for item in desired {
            let operation = if item.unsubscribe_requested {
                CovOperation::Unsubscribe
            } else {
                CovOperation::Subscribe
            };
            let snapshot = CovSnapshot {
                key: item.key.clone(),
                confirmed: item.confirmed,
                lifetime_seconds: if item.unsubscribe_requested {
                    item.lifetime_seconds
                } else {
                    item.lifetime_seconds.max(MIN_LIFETIME_SECONDS)
                },
                cov_increment: item.cov_increment,
                state: CovState::Failed,
                expires_at_ms: None,
                renew_at_ms: None,
                last_error: Some("station_restart_reconciliation_required".to_owned()),
                failed_operation: Some(operation),
                station_generation: 0,
                worker_epoch: 0,
            };
            if restored.insert(item.key, snapshot).is_some() {
                return Err(CovError::AlreadyExists);
            }
        }
        self.subscriptions = restored;
        self.pending.clear();
        self.next_request_id = 1;
        Ok(())
    }

    pub fn snapshot(&self, key: &CovKey) -> Option<CovSnapshot> {
        self.subscriptions.get(key).cloned()
    }
    pub fn snapshots(&self) -> Vec<CovSnapshot> {
        self.subscriptions.values().cloned().collect()
    }
    pub fn len(&self) -> usize {
        self.subscriptions.len()
    }
    pub fn is_empty(&self) -> bool {
        self.subscriptions.is_empty()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn key() -> CovKey {
        CovKey {
            driver_instance_id: "driver-1".to_owned(),
            device_instance: 123,
            object_type: 0,
            object_instance: 9,
            process_identifier: 1,
            property_identifier: None,
            array_index: None,
        }
    }

    #[test]
    fn cov_increment_round_trips_through_desired_state_and_legacy_wal_defaults_to_none() {
        let increment = CovIncrement::new(0.25).unwrap();
        let mut registry = CovRegistry::default();
        let command = registry
            .subscribe_with_increment(key(), true, 300, Some(increment), 0, 7, 3)
            .unwrap();
        assert_eq!(command.cov_increment, Some(increment));
        let desired = registry.desired_subscriptions();
        assert_eq!(desired[0].cov_increment, Some(increment));
        let encoded = serde_json::to_vec(&desired).unwrap();
        let decoded: Vec<CovDesiredSubscription> = serde_json::from_slice(&encoded).unwrap();
        let mut restored = CovRegistry::default();
        restored.restore_desired(decoded).unwrap();
        let replay = restored.worker_restarted("driver-1", 10, 8, 4).unwrap();
        assert_eq!(replay[0].cov_increment, Some(increment));

        let legacy = br#"[{"key":{"driver_instance_id":"driver-1","device_instance":123,"object_type":0,"object_instance":9,"process_identifier":1,"property_identifier":null,"array_index":null},"confirmed":true,"lifetime_seconds":300,"unsubscribe_requested":false}]"#;
        let legacy: Vec<CovDesiredSubscription> = serde_json::from_slice(legacy).unwrap();
        assert_eq!(legacy[0].cov_increment, None);
    }

    #[test]
    fn cov_increment_requires_a_monitored_property() {
        let mut registry = CovRegistry::default();
        let increment = CovIncrement::new(0.5).unwrap();
        assert_eq!(
            registry.subscribe_with_increment(key(), true, 300, Some(increment), 0, 7, 3),
            Err(CovError::InvalidCovIncrement)
        );
    }

    #[test]
    fn reserved_device_instance_is_rejected() {
        let mut invalid = key();
        invalid.device_instance = 4_194_303;
        let mut registry = CovRegistry::default();
        assert_eq!(
            registry.subscribe(invalid, true, 300, 0, 7, 3),
            Err(CovError::InvalidDevice)
        );
    }
    #[test]
    fn cov_increment_rejects_negative_nan_and_infinity() {
        assert!(CovIncrement::new(-0.1).is_err());
        assert!(CovIncrement::new(f32::NAN).is_err());
        assert!(CovIncrement::new(f32::INFINITY).is_err());
        assert!(CovIncrement::new(0.0).is_ok());
    }

    #[test]
    fn durable_intent_restore_replays_with_fresh_fence_and_preserves_unsubscribe() {
        let mut source = CovRegistry::default();
        let subscribe = source.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        source
            .acknowledge("driver-1", subscribe.request_id, 1, 7, 3)
            .unwrap();
        let cancel = source.unsubscribe(&key(), 2, 7, 3).unwrap();
        let encoded = serde_json::to_vec(&source.desired_subscriptions()).unwrap();
        let desired: Vec<CovDesiredSubscription> = serde_json::from_slice(&encoded).unwrap();

        let mut recovered = CovRegistry::default();
        recovered.restore_desired(desired).unwrap();
        let replay = recovered.worker_restarted("driver-1", 10, 8, 4).unwrap();
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].operation, CovOperation::Unsubscribe);
        assert_eq!(replay[0].station_generation, 8);
        assert_eq!(replay[0].worker_epoch, 4);
        assert_ne!(replay[0].request_id, cancel.request_id);
    }

    #[test]
    fn durable_intent_restore_does_not_reuse_transient_request_ids() {
        let mut source = CovRegistry::default();
        let _first = source.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        let desired = source.desired_subscriptions();
        let mut recovered = CovRegistry::default();
        recovered.restore_desired(desired).unwrap();
        let replay = recovered.worker_restarted("driver-1", 10, 8, 4).unwrap();
        assert_eq!(replay[0].operation, CovOperation::Subscribe);
        assert_ne!(replay[0].request_id, 0);
        assert_eq!(replay[0].station_generation, 8);
        assert_eq!(replay[0].worker_epoch, 4);
    }

    #[test]
    fn request_cannot_be_completed_by_a_different_driver_instance() {
        let mut r = CovRegistry::default();
        let command = r.subscribe(key(), false, 300, 1, 7, 3).unwrap();
        assert_eq!(
            r.acknowledge("driver-2", command.request_id, 2, 7, 3),
            Err(CovError::DriverMismatch)
        );
        r.acknowledge("driver-1", command.request_id, 2, 7, 3)
            .unwrap();

        let mut other = key();
        other.driver_instance_id = "driver-2".to_owned();
        let second = r.subscribe(other, false, 300, 3, 7, 9).unwrap();
        assert_eq!(
            r.acknowledge("driver-1", second.request_id, 4, 7, 9),
            Err(CovError::DriverMismatch)
        );
        r.acknowledge("driver-2", second.request_id, 4, 7, 9)
            .unwrap();
    }

    #[test]
    fn renewal_and_restart_are_isolated_per_driver_instance() {
        let mut registry = CovRegistry::default();
        let first_key = key();
        let mut second_key = key();
        second_key.driver_instance_id = "driver-2".to_owned();

        let first = registry
            .subscribe(first_key.clone(), true, 300, 0, 7, 3)
            .unwrap();
        let second = registry
            .subscribe(second_key.clone(), true, 300, 0, 7, 9)
            .unwrap();
        registry
            .acknowledge("driver-1", first.request_id, 1, 7, 3)
            .unwrap();
        registry
            .acknowledge("driver-2", second.request_id, 1, 7, 9)
            .unwrap();

        assert_eq!(registry.tick("driver-1", 48_001, 7, 3).len(), 1);
        assert_eq!(registry.tick("driver-2", 48_001, 7, 9).len(), 1);

        let replay = registry.worker_restarted("driver-1", 48_002, 7, 4).unwrap();
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].key.driver_instance_id, "driver-1");
        let untouched = registry.snapshot(&second_key).unwrap();
        assert_eq!(untouched.worker_epoch, 9);
        assert_eq!(untouched.state, CovState::PendingRenew);
    }

    #[test]
    fn explicit_renewal_requires_active_matching_subscription_and_ack() {
        let mut registry = CovRegistry::default();
        let subscribe = registry.subscribe(key(), true, 300, 1_000, 7, 3).unwrap();
        registry
            .acknowledge("driver-1", subscribe.request_id, 2_000, 7, 3)
            .unwrap();

        assert_eq!(
            registry.renew(&key(), false, 600, 3_000, 7, 3),
            Err(CovError::ConfigurationMismatch)
        );
        let renewal = registry.renew(&key(), true, 600, 3_000, 7, 3).unwrap();
        assert_eq!(renewal.operation, CovOperation::Renew);
        assert_eq!(renewal.lifetime_seconds, 600);
        assert_eq!(
            registry.snapshot(&key()).unwrap().state,
            CovState::PendingRenew
        );
        registry
            .acknowledge("driver-1", renewal.request_id, 4_000, 7, 3)
            .unwrap();
        let active = registry.snapshot(&key()).unwrap();
        assert_eq!(active.state, CovState::Active);
        assert_eq!(active.lifetime_seconds, 600);
        assert_eq!(active.expires_at_ms, Some(604_000));
    }

    #[test]
    fn niagara_minimum_lifetime_is_applied_to_subscribe_renew_and_recovery() {
        let mut registry = CovRegistry::default();
        let command = registry.subscribe(key(), true, 1, 0, 7, 3).unwrap();
        assert_eq!(command.lifetime_seconds, MIN_LIFETIME_SECONDS);
        assert_eq!(
            registry.snapshot(&key()).unwrap().lifetime_seconds,
            MIN_LIFETIME_SECONDS
        );
        registry
            .acknowledge("driver-1", command.request_id, 1, 7, 3)
            .unwrap();

        let renewal = registry.renew(&key(), true, 1, 2, 7, 3).unwrap();
        assert_eq!(renewal.lifetime_seconds, MIN_LIFETIME_SECONDS);

        let mut recovered = CovRegistry::default();
        recovered
            .restore_desired(vec![CovDesiredSubscription {
                key: key(),
                confirmed: true,
                lifetime_seconds: 1,
                cov_increment: None,
                unsubscribe_requested: false,
            }])
            .unwrap();
        assert_eq!(
            recovered.snapshot(&key()).unwrap().lifetime_seconds,
            MIN_LIFETIME_SECONDS
        );
    }

    #[test]
    fn subscribe_ack_and_renewal() {
        let mut r = CovRegistry::default();
        let mut property_key = key();
        property_key.property_identifier = Some(85);
        let increment = CovIncrement::new(0.25).unwrap();
        let c = r
            .subscribe_with_increment(
                property_key.clone(),
                true,
                600,
                Some(increment),
                1_000,
                7,
                3,
            )
            .unwrap();
        r.acknowledge("driver-1", c.request_id, 2_000, 7, 3)
            .unwrap();
        let s = r.snapshot(&property_key).unwrap();
        assert_eq!(s.expires_at_ms, Some(602_000));
        assert_eq!(s.renew_at_ms, Some(482_000));
        assert_eq!(s.cov_increment, Some(increment));
        assert!(r.tick("driver-1", 481_999, 7, 3).is_empty());
        let renew = r.tick("driver-1", 482_000, 7, 3).remove(0);
        assert_eq!(renew.operation, CovOperation::Renew);
        assert_eq!(renew.cov_increment, Some(increment));
    }
    #[test]
    fn unsubscribe_waits_for_ack() {
        let mut r = CovRegistry::default();
        let c = r.subscribe(key(), false, 300, 0, 7, 3).unwrap();
        r.acknowledge("driver-1", c.request_id, 10, 7, 3).unwrap();
        let cancel = r.unsubscribe(&key(), 20, 7, 3).unwrap();
        assert_eq!(r.len(), 1);
        r.acknowledge("driver-1", cancel.request_id, 30, 7, 3)
            .unwrap();
        assert!(r.is_empty());
    }
    #[test]
    fn stale_subscribe_ack_cannot_override_newer_unsubscribe_intent() {
        let mut r = CovRegistry::default();
        let subscribe = r.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        let cancel = r.unsubscribe(&key(), 1, 7, 3).unwrap();

        assert_eq!(
            r.acknowledge("driver-1", subscribe.request_id, 2, 7, 3),
            Err(CovError::OperationSuperseded)
        );
        assert_eq!(
            r.snapshot(&key()).unwrap().state,
            CovState::PendingUnsubscribe
        );
        r.acknowledge("driver-1", cancel.request_id, 3, 7, 3)
            .unwrap();
        assert!(r.is_empty());
    }
    #[test]
    fn stale_subscribe_timeout_cannot_override_newer_unsubscribe_intent() {
        let mut r = CovRegistry::default();
        let subscribe = r.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        let cancel = r.unsubscribe(&key(), 1, 7, 3).unwrap();

        assert_eq!(
            r.fail("driver-1", subscribe.request_id, "timeout", 7, 3),
            Err(CovError::OperationSuperseded)
        );
        assert_eq!(
            r.snapshot(&key()).unwrap().state,
            CovState::PendingUnsubscribe
        );
        let replay = r.worker_restarted("driver-1", 3, 8, 4).unwrap();
        assert_eq!(replay[0].operation, CovOperation::Unsubscribe);
        assert_eq!(replay[0].lifetime_seconds, 0);
        let _ = cancel;
    }
    #[test]
    fn repeated_restart_notification_for_same_worker_epoch_is_idempotent() {
        let mut registry = CovRegistry::default();
        let first = registry.subscribe(key(), true, 300, 0, 7, 3).unwrap();

        assert!(registry
            .worker_restarted("driver-1", 1, 7, 3)
            .unwrap()
            .is_empty());
        assert_eq!(
            registry.snapshot(&key()).unwrap().state,
            CovState::PendingSubscribe
        );
        // A duplicate lifecycle notification must not invalidate the original
        // Station request correlation token.
        registry
            .acknowledge("driver-1", first.request_id, 2, 7, 3)
            .unwrap();
        assert_eq!(registry.snapshot(&key()).unwrap().state, CovState::Active);
    }

    #[test]
    fn repeated_restart_notification_retries_failed_command_on_same_worker_epoch() {
        let mut registry = CovRegistry::default();
        let first = registry.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        registry
            .fail("driver-1", first.request_id, "worker_dispatch_failed", 7, 3)
            .unwrap();

        let retry = registry.worker_restarted("driver-1", 2, 7, 3).unwrap();
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].operation, CovOperation::Subscribe);
        assert_ne!(retry[0].request_id, first.request_id);
        assert_eq!(retry[0].station_generation, 7);
        assert_eq!(retry[0].worker_epoch, 3);
        assert_eq!(
            registry.snapshot(&key()).unwrap().state,
            CovState::PendingSubscribe
        );
    }

    #[test]
    fn restart_resubscribes_with_new_fence_and_stale_ack_is_rejected() {
        let mut r = CovRegistry::default();
        let c = r.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        assert_eq!(
            r.acknowledge("driver-1", c.request_id, 1, 8, 3),
            Err(CovError::StaleFence)
        );
        let replay = r.worker_restarted("driver-1", 2, 8, 4).unwrap();
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].station_generation, 8);
        assert_eq!(replay[0].worker_epoch, 4);
    }
    #[test]
    fn unsubscribe_supersedes_pending_subscribe_and_ignores_late_ack() {
        let mut r = CovRegistry::default();
        let subscribe = r.subscribe(key(), true, 120, 0, 7, 3).unwrap();
        let cancel = r.unsubscribe(&key(), 1, 7, 3).unwrap();
        assert_eq!(cancel.operation, CovOperation::Unsubscribe);
        assert_eq!(r.len(), 1);
        assert_eq!(
            r.acknowledge("driver-1", subscribe.request_id, 2, 7, 3),
            Err(CovError::OperationSuperseded)
        );
        assert_eq!(
            r.snapshot(&key()).unwrap().state,
            CovState::PendingUnsubscribe
        );
        r.acknowledge("driver-1", cancel.request_id, 3, 7, 3)
            .unwrap();
        assert!(r.is_empty());
    }
    #[test]
    fn duplicate_unsubscribe_is_rejected_while_ack_is_pending() {
        let mut r = CovRegistry::default();
        let subscribe = r.subscribe(key(), false, 300, 0, 7, 3).unwrap();
        r.acknowledge("driver-1", subscribe.request_id, 1, 7, 3)
            .unwrap();
        let cancel = r.unsubscribe(&key(), 2, 7, 3).unwrap();
        assert_eq!(
            r.unsubscribe(&key(), 3, 7, 3),
            Err(CovError::OperationPending)
        );
        assert_eq!(r.len(), 1);
        r.acknowledge("driver-1", cancel.request_id, 4, 7, 3)
            .unwrap();
        assert!(r.is_empty());
    }
    #[test]
    fn failed_subscribe_can_be_retried_with_new_request_id() {
        let mut r = CovRegistry::default();
        let first = r.subscribe(key(), true, 120, 0, 7, 3).unwrap();
        r.fail("driver-1", first.request_id, "remote_reject", 7, 3)
            .unwrap();
        let retry = r.retry_failed(&key(), 20, 7, 3).unwrap();
        assert_eq!(retry.operation, CovOperation::Subscribe);
        assert_ne!(retry.request_id, first.request_id);
        assert_eq!(
            r.snapshot(&key()).unwrap().state,
            CovState::PendingSubscribe
        );
    }
    #[test]
    fn failed_unsubscribe_retries_unsubscribe_not_subscribe() {
        let mut r = CovRegistry::default();
        let first = r.subscribe(key(), false, 300, 0, 7, 3).unwrap();
        r.acknowledge("driver-1", first.request_id, 10, 7, 3)
            .unwrap();
        let cancel = r.unsubscribe(&key(), 20, 7, 3).unwrap();
        r.fail("driver-1", cancel.request_id, "timeout", 7, 3)
            .unwrap();
        let retry = r.retry_failed(&key(), 40, 7, 3).unwrap();
        assert_eq!(retry.operation, CovOperation::Unsubscribe);
        assert_eq!(
            r.snapshot(&key()).unwrap().state,
            CovState::PendingUnsubscribe
        );
        r.acknowledge("driver-1", retry.request_id, 50, 7, 3)
            .unwrap();
        assert!(r.is_empty());
    }
    #[test]
    fn failed_renew_retries_renew() {
        let mut r = CovRegistry::default();
        let first = r.subscribe(key(), true, 100, 0, 7, 3).unwrap();
        r.acknowledge("driver-1", first.request_id, 1, 7, 3)
            .unwrap();
        let renew = r.tick("driver-1", 80_001, 7, 3).pop().unwrap();
        r.fail("driver-1", renew.request_id, "remote_error", 7, 3)
            .unwrap();
        let retry = r.retry_failed(&key(), 80_010, 7, 3).unwrap();
        assert_eq!(retry.operation, CovOperation::Renew);
    }
    #[test]
    fn restart_retries_pending_unsubscribe_without_resubscribing() {
        let mut r = CovRegistry::default();
        let first = r.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        r.acknowledge("driver-1", first.request_id, 10, 7, 3)
            .unwrap();
        let cancel = r.unsubscribe(&key(), 20, 7, 3).unwrap();
        assert_eq!(cancel.operation, CovOperation::Unsubscribe);

        let replay = r.worker_restarted("driver-1", 30, 8, 4).unwrap();
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].operation, CovOperation::Unsubscribe);
        assert_eq!(replay[0].lifetime_seconds, 0);
        assert_eq!(
            r.snapshot(&key()).unwrap().state,
            CovState::PendingUnsubscribe
        );
    }
    #[test]
    fn unsubscribe_ack_discards_older_inflight_subscription_response() {
        let mut r = CovRegistry::default();
        let subscribe = r.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        let cancel = r.unsubscribe(&key(), 1, 7, 3).unwrap();

        r.acknowledge("driver-1", cancel.request_id, 2, 7, 3)
            .unwrap();
        assert!(r.is_empty());
        assert_eq!(
            r.acknowledge("driver-1", subscribe.request_id, 3, 7, 3),
            Err(CovError::UnknownRequestId)
        );
        assert!(r.pending.is_empty());
    }
    #[test]
    fn restart_retries_failed_unsubscribe_without_resubscribing() {
        let mut r = CovRegistry::default();
        let first = r.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        r.acknowledge("driver-1", first.request_id, 10, 7, 3)
            .unwrap();
        let cancel = r.unsubscribe(&key(), 20, 7, 3).unwrap();
        r.fail("driver-1", cancel.request_id, "timeout", 7, 3)
            .unwrap();

        let replay = r.worker_restarted("driver-1", 30, 8, 4).unwrap();
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].operation, CovOperation::Unsubscribe);
        assert_eq!(replay[0].lifetime_seconds, 0);
    }
    #[test]
    fn request_id_pool_reserves_zero_and_uses_all_255_stack_ids() {
        let mut registry = CovRegistry::default();
        let mut ids = std::collections::BTreeSet::new();
        let mut commands = Vec::with_capacity(MAX_SUBSCRIPTIONS);

        for process_identifier in 0..MAX_SUBSCRIPTIONS as u32 {
            let mut subscription_key = key();
            subscription_key.process_identifier = process_identifier;
            let command = registry
                .subscribe(subscription_key, true, 300, 0, 7, 3)
                .unwrap();
            assert_ne!(
                command.request_id, 0,
                "zero is the C stack failure sentinel"
            );
            assert!(
                ids.insert(command.request_id),
                "invoke ID reused while pending"
            );
            commands.push(command);
        }

        assert_eq!(ids.len(), 255);
        assert_eq!(commands.first().unwrap().request_id, 1);
        assert_eq!(commands.last().unwrap().request_id, 255);
        assert_eq!(registry.pending.len(), MAX_SUBSCRIPTIONS);

        let mut overflow_key = key();
        overflow_key.process_identifier = MAX_SUBSCRIPTIONS as u32;
        assert_eq!(
            registry.subscribe(overflow_key, true, 300, 0, 7, 3),
            Err(CovError::Capacity)
        );
    }

    #[test]
    fn request_id_pool_wraps_without_allocating_zero() {
        let mut registry = CovRegistry::default();
        let mut ids = std::collections::BTreeSet::new();
        for process_identifier in 0..MAX_SUBSCRIPTIONS as u32 {
            let mut subscription_key = key();
            subscription_key.process_identifier = process_identifier;
            let command = registry
                .subscribe(subscription_key, true, 300, 0, 7, 3)
                .unwrap();
            ids.insert(command.request_id);
        }
        assert_eq!(ids.len(), 255);

        // Free one transaction and force the allocator to cross the 255 -> 1
        // boundary while every other invoke ID remains in flight.
        let first_key = registry
            .pending
            .get(&1)
            .expect("first invoke ID exists")
            .key
            .clone();
        registry.pending.remove(&1);
        registry.subscriptions.remove(&first_key);
        let mut next_key = key();
        next_key.process_identifier = 999;
        let next = registry.subscribe(next_key, true, 300, 0, 7, 3).unwrap();
        assert_eq!(next.request_id, 1);
        assert_ne!(next.request_id, 0);
    }

    #[test]
    fn timeout_becomes_failed_and_property_reference_is_validated() {
        let mut r = CovRegistry::default();
        let c = r.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        r.tick("driver-1", REQUEST_TIMEOUT_MS, 7, 3);
        assert_eq!(r.snapshot(&key()).unwrap().state, CovState::Failed);
        let mut bad = key();
        bad.array_index = Some(0);
        assert_eq!(
            r.subscribe(bad, true, 300, 0, 7, 3),
            Err(CovError::InvalidPropertyReference)
        );
        assert_eq!(c.operation, CovOperation::Subscribe);
    }
    #[test]
    fn failed_cov_operation_retries_after_bounded_backoff_with_same_operation() {
        let mut registry = CovRegistry::default();
        let command = registry.subscribe(key(), true, 300, 0, 7, 3).unwrap();

        registry.tick("driver-1", REQUEST_TIMEOUT_MS, 7, 3);
        assert_eq!(registry.snapshot(&key()).unwrap().state, CovState::Failed);

        let too_early = registry.tick(
            "driver-1",
            REQUEST_TIMEOUT_MS + COV_RETRY_BACKOFF_MS - 1,
            7,
            3,
        );
        assert!(too_early.is_empty());

        let retry = registry.tick("driver-1", REQUEST_TIMEOUT_MS + COV_RETRY_BACKOFF_MS, 7, 3);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].operation, CovOperation::Subscribe);
        assert_ne!(retry[0].request_id, command.request_id);
        assert_eq!(
            registry.snapshot(&key()).unwrap().state,
            CovState::PendingSubscribe
        );
    }

    #[test]
    fn timeout_uses_the_target_driver_instance_not_a_hard_coded_driver() {
        let mut registry = CovRegistry::default();
        let mut subscription_key = key();
        subscription_key.driver_instance_id = "driver-b".to_owned();
        let command = registry
            .subscribe(subscription_key.clone(), true, 300, 0, 7, 3)
            .unwrap();

        registry.tick("driver-b", REQUEST_TIMEOUT_MS, 7, 3);

        assert!(!registry.pending.contains_key(&command.request_id));
        assert_eq!(
            registry.snapshot(&subscription_key).unwrap().state,
            CovState::Failed
        );
    }

    #[test]
    fn expired_old_fence_retires_request_id_without_mutating_new_snapshot() {
        let mut r = CovRegistry::default();
        let command = r.subscribe(key(), true, 300, 0, 7, 3).unwrap();
        let snapshot = r.subscriptions.get_mut(&key()).unwrap();
        snapshot.station_generation = 8;
        snapshot.worker_epoch = 4;

        r.tick("driver-1", REQUEST_TIMEOUT_MS, 8, 4);

        assert!(!r.pending.contains_key(&command.request_id));
        let snapshot = r.snapshot(&key()).unwrap();
        assert_eq!(snapshot.state, CovState::PendingSubscribe);
        assert_eq!(snapshot.station_generation, 8);
        assert_eq!(snapshot.worker_epoch, 4);
    }
}

//! Rust-owned BACnet COV change evaluation and delivery acknowledgement.
//!
//! Niagara archive inventory identifies BIBacnetCovSource and BBacnetCovWorker
//! as distinct export-source and server-worker surfaces. The archive inventory
//! does not expose their exact algorithms; this module implements AVIC-native
//! publication semantics over the transferred subscription contract.
//!
//! Candidate creation is pure: it never advances a delivered revision. The
//! caller may advance publisher state only after the C Worker reports successful
//! unconfirmed transmission or a confirmed-notification acknowledgement.
//! The C Worker remains an encoder/transport and cannot authorize publication.

use crate::bacnet_server_contract::{BacnetObjectId, BacnetServerValue};
use crate::bacnet_server_cov::{
    BacnetCovPropertyReference, BacnetCovSubscriber, BacnetCovSubscriptionTable,
    BACNET_COV_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovSourceSnapshot {
    pub object: BacnetObjectId,
    pub property: BacnetCovPropertyReference,
    pub value: BacnetServerValue,
    pub source_revision: u64,
    pub station_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovDeliveryCandidate {
    pub subscription_key: String,
    pub subscription_revision: u64,
    pub station_generation: u64,
    pub subscriber: BacnetCovSubscriber,
    pub monitored_object: BacnetObjectId,
    pub monitored_property: BacnetCovPropertyReference,
    pub confirmed_notifications: bool,
    /// Remaining subscription lifetime carried into BACnet COV Notification.
    /// Zero represents an indefinite subscription.
    #[serde(default)]
    pub time_remaining_seconds: u32,
    pub source_revision: u64,
    pub value: BacnetServerValue,
}

/// Niagara BBacnetCovWorker-compatible bounded queues, partitioned by recipient endpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovDeliveryQueue {
    pub max_queue_size_per_endpoint: usize,
    queues: BTreeMap<String, VecDeque<BacnetCovDeliveryCandidate>>,
    /// Claimed work remains owned by Station until transport completion.
    in_flight: BTreeMap<u64, BacnetCovDeliveryLease>,
    /// Retry counters/deadlines are keyed by subscription revision so a renewal
    /// cannot inherit an old endpoint's failure backoff.
    #[serde(default)]
    retry_state: BTreeMap<String, BacnetCovRetryState>,
    /// Bounded idempotency receipts for settlement retries after a lost RPC reply.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    terminal_deliveries: BTreeMap<u64, BacnetCovTerminalDelivery>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    terminal_order: VecDeque<u64>,
    next_delivery_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetCovRetryState {
    attempts: u32,
    not_before_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetCovSettlement {
    Complete,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BacnetCovTerminalDelivery {
    station_generation: u64,
    settlement: BacnetCovSettlement,
}

const MAX_TERMINAL_DELIVERIES: usize = 4_096;
const BACNET_COV_RETRY_INITIAL_MS: u64 = 25;
const BACNET_COV_RETRY_MAX_MS: u64 = 5_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovDeliveryLease {
    pub delivery_id: u64,
    pub candidate: BacnetCovDeliveryCandidate,
    pub attempt: u32,
    pub lease_deadline_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetCovQueueInsert {
    Enqueued,
    Coalesced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetCovQueueError {
    InvalidCapacity,
    Full,
    StaleCandidate,
}

impl Default for BacnetCovDeliveryQueue {
    fn default() -> Self {
        Self {
            // Niagara BBacnetCovWorker declares maxQueueSize with default 1000.
            max_queue_size_per_endpoint: 1_000,
            queues: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            retry_state: BTreeMap::new(),
            terminal_deliveries: BTreeMap::new(),
            terminal_order: VecDeque::new(),
            next_delivery_id: 1,
        }
    }
}

impl BacnetCovDeliveryQueue {
    pub fn with_capacity(max_queue_size_per_endpoint: usize) -> Result<Self, BacnetCovQueueError> {
        if max_queue_size_per_endpoint == 0 {
            return Err(BacnetCovQueueError::InvalidCapacity);
        }
        Ok(Self {
            max_queue_size_per_endpoint,
            queues: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            retry_state: BTreeMap::new(),
            terminal_deliveries: BTreeMap::new(),
            terminal_order: VecDeque::new(),
            next_delivery_id: 1,
        })
    }

    fn endpoint_key(subscriber: &BacnetCovSubscriber) -> String {
        format!("{}|{}", subscriber.address, subscriber.port)
    }

    /// Enqueue by recipient. If a recipient queue is full, a pending item for
    /// the same subscription is coalesced to its newest source revision, just
    /// as Niagara's ICoalesceable queue path does; unrelated subscriptions are
    /// never silently discarded.
    pub fn enqueue(
        &mut self,
        candidate: BacnetCovDeliveryCandidate,
    ) -> Result<BacnetCovQueueInsert, BacnetCovQueueError> {
        if self.max_queue_size_per_endpoint == 0 {
            return Err(BacnetCovQueueError::InvalidCapacity);
        }
        let key = Self::endpoint_key(&candidate.subscriber);
        let queue = self.queues.entry(key).or_default();
        if queue.len() < self.max_queue_size_per_endpoint {
            queue.push_back(candidate);
            return Ok(BacnetCovQueueInsert::Enqueued);
        }
        let Some(pending) = queue
            .iter_mut()
            .find(|pending| pending.subscription_key == candidate.subscription_key)
        else {
            return Err(BacnetCovQueueError::Full);
        };
        if pending.station_generation != candidate.station_generation
            || pending.subscription_revision != candidate.subscription_revision
        {
            return Err(BacnetCovQueueError::StaleCandidate);
        }
        if candidate.source_revision <= pending.source_revision {
            return Err(BacnetCovQueueError::StaleCandidate);
        }
        *pending = candidate;
        Ok(BacnetCovQueueInsert::Coalesced)
    }

    /// Pop an item that is immediately eligible at the monotonic origin.
    /// Production delivery must use `claim_next`, which supplies the real clock
    /// and preserves lease ownership.
    pub fn pop_next(
        &mut self,
        subscriber: &BacnetCovSubscriber,
    ) -> Option<BacnetCovDeliveryCandidate> {
        self.pop_ready(subscriber, 0)
    }

    fn retry_key(candidate: &BacnetCovDeliveryCandidate) -> String {
        format!(
            "{}|{}",
            candidate.subscription_key, candidate.subscription_revision
        )
    }

    fn pop_ready(
        &mut self,
        subscriber: &BacnetCovSubscriber,
        now_ms: u64,
    ) -> Option<BacnetCovDeliveryCandidate> {
        let endpoint = Self::endpoint_key(subscriber);
        let queue = self.queues.get_mut(&endpoint)?;
        let index = queue.iter().position(|candidate| {
            self.retry_state
                .get(&Self::retry_key(candidate))
                .is_none_or(|retry| retry.not_before_ms <= now_ms)
        })?;
        let candidate = queue.remove(index);
        if queue.is_empty() {
            self.queues.remove(&endpoint);
        }
        candidate
    }

    /// Claim one pending notification without losing ownership on transport failure.
    /// The lease is Station-owned and can be recovered after timeout or Worker restart.
    pub fn claim_next(
        &mut self,
        subscriber: &BacnetCovSubscriber,
        now_ms: u64,
        lease_ms: u64,
    ) -> Option<BacnetCovDeliveryLease> {
        if lease_ms == 0 {
            return None;
        }
        self.requeue_expired(now_ms);
        let delivery_id = self.next_delivery_id;
        let next_delivery_id = delivery_id.checked_add(1)?;
        let lease_deadline_ms = now_ms.checked_add(lease_ms)?;
        let candidate = self.pop_ready(subscriber, now_ms)?;
        self.next_delivery_id = next_delivery_id;
        let retry_key = Self::retry_key(&candidate);
        let attempt = self
            .retry_state
            .get(&retry_key)
            .map_or(1, |retry| retry.attempts.saturating_add(1));
        let lease = BacnetCovDeliveryLease {
            delivery_id,
            candidate,
            attempt,
            lease_deadline_ms,
        };
        self.in_flight.insert(delivery_id, lease.clone());
        Some(lease)
    }

    /// Claim the next eligible notification across all subscriber endpoints.
    /// Iteration is deterministic (endpoint key order, then queue order) and
    /// keeps the queue's existing retry and lease invariants.
    pub fn claim_next_any(&mut self, now_ms: u64, lease_ms: u64) -> Option<BacnetCovDeliveryLease> {
        if lease_ms == 0 {
            return None;
        }
        self.requeue_expired(now_ms);
        let subscriber = self.queues.values().find_map(|queue| {
            queue.iter().find_map(|candidate| {
                let ready = self
                    .retry_state
                    .get(&Self::retry_key(candidate))
                    .is_none_or(|retry| retry.not_before_ms <= now_ms);
                ready.then(|| candidate.subscriber.clone())
            })
        })?;
        self.claim_next(&subscriber, now_ms, lease_ms)
    }

    /// Borrow the candidate held by an active lease without releasing it.
    /// Station validates/commits delivery state before calling `complete`, so
    /// an acknowledgement bookkeeping error cannot silently lose the lease.
    pub fn candidate_for_delivery(&self, delivery_id: u64) -> Option<&BacnetCovDeliveryCandidate> {
        self.in_flight
            .get(&delivery_id)
            .map(|lease| &lease.candidate)
    }

    /// Return a claimed item to pending after a failed send. The retry delay is
    /// supplied by Station policy; the candidate and source revision are preserved.
    fn remember_terminal(
        &mut self,
        delivery_id: u64,
        station_generation: u64,
        settlement: BacnetCovSettlement,
    ) {
        self.terminal_deliveries.insert(
            delivery_id,
            BacnetCovTerminalDelivery {
                station_generation,
                settlement,
            },
        );
        self.terminal_order.push_back(delivery_id);
        while self.terminal_order.len() > MAX_TERMINAL_DELIVERIES {
            if let Some(expired) = self.terminal_order.pop_front() {
                self.terminal_deliveries.remove(&expired);
            }
        }
    }

    /// Return the bounded terminal receipt for a delivery ID. StationRuntime
    /// checks its generation and settlement action before acknowledging a retry.
    pub fn terminal_outcome(&self, delivery_id: u64) -> Option<(u64, BacnetCovSettlement)> {
        self.terminal_deliveries
            .get(&delivery_id)
            .map(|receipt| (receipt.station_generation, receipt.settlement))
    }

    pub fn return_failed(
        &mut self,
        delivery_id: u64,
        now_ms: u64,
    ) -> Option<BacnetCovDeliveryCandidate> {
        let lease = self.in_flight.remove(&delivery_id)?;
        let key = Self::endpoint_key(&lease.candidate.subscriber);
        let queue = self.queues.entry(key).or_default();
        if queue.len() >= self.max_queue_size_per_endpoint {
            if let Some(existing) = queue.iter_mut().find(|item| {
                item.subscription_key == lease.candidate.subscription_key
                    && item.subscription_revision == lease.candidate.subscription_revision
                    && item.station_generation == lease.candidate.station_generation
            }) {
                if lease.candidate.source_revision > existing.source_revision {
                    *existing = lease.candidate.clone();
                }
            } else {
                // Keep the in-flight item recoverable rather than silently dropping it.
                self.in_flight.insert(delivery_id, lease);
                return None;
            }
        } else {
            queue.push_back(lease.candidate.clone());
        }
        let retry_key = Self::retry_key(&lease.candidate);
        self.remember_terminal(
            delivery_id,
            lease.candidate.station_generation,
            BacnetCovSettlement::Failed,
        );
        let attempts = lease.attempt;
        let shift = attempts.saturating_sub(1).min(16);
        let delay = BACNET_COV_RETRY_INITIAL_MS
            .saturating_mul(1u64 << shift)
            .min(BACNET_COV_RETRY_MAX_MS);
        self.retry_state.insert(
            retry_key,
            BacnetCovRetryState {
                attempts,
                not_before_ms: now_ms.saturating_add(delay),
            },
        );
        Some(lease.candidate)
    }

    /// Complete only a known in-flight delivery ID. Duplicate/late ACKs are inert.
    pub fn complete(&mut self, delivery_id: u64) -> Option<BacnetCovDeliveryCandidate> {
        let lease = self.in_flight.remove(&delivery_id)?;
        self.retry_state.remove(&Self::retry_key(&lease.candidate));
        self.remember_terminal(
            delivery_id,
            lease.candidate.station_generation,
            BacnetCovSettlement::Complete,
        );
        Some(lease.candidate)
    }

    /// Expired leases are returned to their recipient queues for a new attempt.
    pub fn requeue_expired(&mut self, now_ms: u64) -> usize {
        let expired: Vec<u64> = self
            .in_flight
            .iter()
            .filter_map(|(id, lease)| (lease.lease_deadline_ms <= now_ms).then_some(*id))
            .collect();
        let mut returned = 0usize;
        for id in expired {
            if self.return_failed(id, now_ms).is_some() {
                returned += 1;
            }
        }
        returned
    }

    /// Reconcile a serialized queue after Station process restart.
    ///
    /// Monotonic timestamps belong to the previous process clock origin and
    /// must never be compared with the new Station clock. Pending retry
    /// deadlines are therefore rebased to `now_ms`; every in-flight lease is
    /// returned to the queue through the normal retry path. Delivery remains
    /// at-least-once: a notification sent before the crash but not durably
    /// completed may be sent again.
    pub fn recover_after_restart(&mut self, now_ms: u64) -> usize {
        for retry in self.retry_state.values_mut() {
            retry.not_before_ms = now_ms;
        }

        let in_flight_ids: Vec<u64> = self.in_flight.keys().copied().collect();
        let mut recovered = 0usize;
        for delivery_id in in_flight_ids {
            if self.return_failed(delivery_id, now_ms).is_some() {
                recovered += 1;
            }
        }
        recovered
    }

    pub fn in_flight_len(&self) -> usize {
        self.in_flight.len()
    }

    pub fn remove_subscription(&mut self, subscription_key: &str) -> usize {
        let mut removed = 0usize;
        self.queues.retain(|_, queue| {
            let before = queue.len();
            queue.retain(|candidate| candidate.subscription_key != subscription_key);
            removed += before - queue.len();
            !queue.is_empty()
        });
        let before = self.in_flight.len();
        self.in_flight
            .retain(|_, lease| lease.candidate.subscription_key != subscription_key);
        removed += before - self.in_flight.len();
        let prefix = format!("{subscription_key}|");
        self.retry_state.retain(|key, _| !key.starts_with(&prefix));
        removed
    }

    pub fn expire_generation(&mut self, active_generation: u64) -> usize {
        let mut removed = 0usize;
        self.queues.retain(|_, queue| {
            let before = queue.len();
            queue.retain(|candidate| candidate.station_generation == active_generation);
            removed += before - queue.len();
            !queue.is_empty()
        });
        let before = self.in_flight.len();
        self.in_flight
            .retain(|_, lease| lease.candidate.station_generation == active_generation);
        removed += before - self.in_flight.len();

        let active_retry_keys: BTreeSet<String> = self
            .queues
            .values()
            .flat_map(|queue| queue.iter())
            .chain(self.in_flight.values().map(|lease| &lease.candidate))
            .map(Self::retry_key)
            .collect();
        self.retry_state
            .retain(|key, _| active_retry_keys.contains(key));
        self.terminal_deliveries
            .retain(|_, receipt| receipt.station_generation == active_generation);
        let retained_terminal_ids: BTreeSet<u64> =
            self.terminal_deliveries.keys().copied().collect();
        self.terminal_order
            .retain(|id| retained_terminal_ids.contains(id));
        removed
    }

    pub fn queued_for(&self, subscriber: &BacnetCovSubscriber) -> usize {
        self.queues
            .get(&Self::endpoint_key(subscriber))
            .map_or(0, VecDeque::len)
    }

    pub fn validate(&self) -> Result<(), BacnetCovQueueError> {
        let active_retry_keys: BTreeSet<String> = self
            .queues
            .values()
            .flat_map(|queue| queue.iter())
            .chain(self.in_flight.values().map(|lease| &lease.candidate))
            .map(Self::retry_key)
            .collect();
        if self.max_queue_size_per_endpoint == 0
            || self.next_delivery_id == 0
            || self.terminal_order.len() > MAX_TERMINAL_DELIVERIES
            || self.terminal_order.len() != self.terminal_deliveries.len()
            || self
                .terminal_order
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
                .len()
                != self.terminal_order.len()
            || self.terminal_order.iter().any(|id| {
                *id == 0
                    || *id >= self.next_delivery_id
                    || !self.terminal_deliveries.contains_key(id)
            })
            || self.terminal_deliveries.iter().any(|(id, receipt)| {
                *id == 0 || *id >= self.next_delivery_id || receipt.station_generation == 0
            })
            || self.in_flight.iter().any(|(id, lease)| {
                *id != lease.delivery_id
                    || *id == 0
                    || *id >= self.next_delivery_id
                    || lease.lease_deadline_ms == 0
            })
            || self
                .queues
                .values()
                .any(|queue| queue.is_empty() || queue.len() > self.max_queue_size_per_endpoint)
            || self
                .retry_state
                .iter()
                .any(|(key, retry)| retry.attempts == 0 || !active_retry_keys.contains(key))
        {
            return Err(BacnetCovQueueError::InvalidCapacity);
        }
        Ok(())
    }

    /// Validate every pending/in-flight candidate against the live durable
    /// subscription table. A checksummed journal must not resurrect deliveries
    /// for a canceled or renewed subscription revision.
    pub fn validate_against(
        &self,
        subscriptions: &BacnetCovSubscriptionTable,
    ) -> Result<(), BacnetCovQueueError> {
        self.validate()?;
        let candidate_is_valid = |candidate: &BacnetCovDeliveryCandidate| {
            subscriptions
                .subscriptions
                .get(&candidate.subscription_key)
                .is_some_and(|subscription| {
                    candidate.source_revision != 0
                        && candidate.subscription_revision == subscription.revision
                        && candidate.station_generation == subscription.station_generation
                        && candidate.subscriber == subscription.subscriber
                        && candidate.monitored_object == subscription.monitored_object
                        && candidate.monitored_property == subscription.monitored_property
                        && candidate.confirmed_notifications == subscription.confirmed_notifications
                        && !matches!(
                            &candidate.value,
                            BacnetServerValue::Real(value) if !value.is_finite()
                        )
                })
        };
        if self.queues.iter().any(|(endpoint, queue)| {
            queue.iter().any(|candidate| {
                endpoint != &Self::endpoint_key(&candidate.subscriber)
                    || !candidate_is_valid(candidate)
            })
        }) || self
            .in_flight
            .values()
            .any(|lease| !candidate_is_valid(&lease.candidate))
        {
            return Err(BacnetCovQueueError::StaleCandidate);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovPublisherState {
    pub subscription_revision: u64,
    pub station_generation: u64,
    pub last_source_revision: u64,
    pub last_value: BacnetServerValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovPublisherStateTable {
    pub schema_version: u16,
    pub states: BTreeMap<String, BacnetCovPublisherState>,
}

impl Default for BacnetCovPublisherStateTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_COV_SCHEMA_VERSION,
            states: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetCovPublishError {
    InvalidSourceRevision,
    InvalidStationGeneration,
    NonFiniteSourceValue,
    InvalidCovIncrementType,
    UnknownOrStaleSubscription,
    StaleSourceRevision,
    UnsupportedSchemaVersion,
}

fn numeric_value(value: &BacnetServerValue) -> Option<f64> {
    match value {
        BacnetServerValue::Real(value) => Some(*value),
        BacnetServerValue::Unsigned(value) => Some(f64::from(*value)),
        BacnetServerValue::Signed(value) => Some(f64::from(*value)),
        _ => None,
    }
}

fn value_is_finite(value: &BacnetServerValue) -> bool {
    !matches!(value, BacnetServerValue::Real(number) if !number.is_finite())
}

/// Build notification candidates for one committed source snapshot.
/// No subscription or publisher state is mutated by this function.
pub fn evaluate_cov_change(
    subscriptions: &BacnetCovSubscriptionTable,
    publisher_state: &BacnetCovPublisherStateTable,
    source: &BacnetCovSourceSnapshot,
    active_station_generation: u64,
    now_monotonic_ms: u64,
) -> Result<Vec<BacnetCovDeliveryCandidate>, BacnetCovPublishError> {
    if source.source_revision == 0 {
        return Err(BacnetCovPublishError::InvalidSourceRevision);
    }
    if source.station_generation == 0 || active_station_generation == 0 {
        return Err(BacnetCovPublishError::InvalidStationGeneration);
    }
    if source.station_generation != active_station_generation {
        return Ok(Vec::new());
    }
    if !value_is_finite(&source.value) {
        return Err(BacnetCovPublishError::NonFiniteSourceValue);
    }
    if publisher_state.schema_version != BACNET_COV_SCHEMA_VERSION {
        return Err(BacnetCovPublishError::UnsupportedSchemaVersion);
    }

    let mut candidates = Vec::new();
    for (key, subscription) in &subscriptions.subscriptions {
        if subscription.monitored_object != source.object
            || subscription.monitored_property != source.property
            || subscription.station_generation != active_station_generation
            || subscription.is_expired_at(now_monotonic_ms)
            || subscription
                .last_delivered_source_revision
                .is_some_and(|revision| source.source_revision <= revision)
        {
            continue;
        }

        let previous = publisher_state.states.get(key).filter(|state| {
            state.subscription_revision == subscription.revision
                && state.station_generation == active_station_generation
        });

        let changed = match previous {
            None => true,
            Some(previous) if previous.last_value == source.value => false,
            Some(previous) => match subscription.cov_increment {
                None => true,
                Some(increment) => {
                    let before = numeric_value(&previous.last_value)
                        .ok_or(BacnetCovPublishError::InvalidCovIncrementType)?;
                    let after = numeric_value(&source.value)
                        .ok_or(BacnetCovPublishError::InvalidCovIncrementType)?;
                    let delta = (after - before).abs();
                    delta > 0.0 && delta >= increment
                }
            },
        };

        if changed {
            candidates.push(BacnetCovDeliveryCandidate {
                subscription_key: key.clone(),
                subscription_revision: subscription.revision,
                station_generation: subscription.station_generation,
                subscriber: subscription.subscriber.clone(),
                monitored_object: subscription.monitored_object,
                monitored_property: subscription.monitored_property,
                confirmed_notifications: subscription.confirmed_notifications,
                time_remaining_seconds: subscription
                    .expires_at_monotonic_ms
                    .map(|deadline| deadline.saturating_sub(now_monotonic_ms).div_ceil(1_000))
                    .unwrap_or(0)
                    .min(u32::MAX as u64) as u32,
                source_revision: source.source_revision,
                value: source.value.clone(),
            });
        }
    }
    Ok(candidates)
}

/// Commit delivery state only after transport success; for confirmed COV this
/// means after the matching BACnet SimpleACK has been received.
pub fn acknowledge_cov_delivery(
    subscriptions: &mut BacnetCovSubscriptionTable,
    publisher_state: &mut BacnetCovPublisherStateTable,
    candidate: &BacnetCovDeliveryCandidate,
    active_station_generation: u64,
) -> Result<(), BacnetCovPublishError> {
    if candidate.station_generation == 0
        || candidate.station_generation != active_station_generation
    {
        return Err(BacnetCovPublishError::UnknownOrStaleSubscription);
    }
    let subscription = subscriptions
        .get_mut(&candidate.subscription_key)
        .ok_or(BacnetCovPublishError::UnknownOrStaleSubscription)?;
    if subscription.revision != candidate.subscription_revision
        || subscription.station_generation != candidate.station_generation
        || subscription.subscriber != candidate.subscriber
        || subscription.monitored_object != candidate.monitored_object
        || subscription.monitored_property != candidate.monitored_property
    {
        return Err(BacnetCovPublishError::UnknownOrStaleSubscription);
    }
    if subscription
        .last_delivered_source_revision
        .is_some_and(|revision| candidate.source_revision <= revision)
    {
        return Err(BacnetCovPublishError::StaleSourceRevision);
    }
    if !value_is_finite(&candidate.value) {
        return Err(BacnetCovPublishError::NonFiniteSourceValue);
    }

    subscription.last_delivered_source_revision = Some(candidate.source_revision);
    publisher_state.states.insert(
        candidate.subscription_key.clone(),
        BacnetCovPublisherState {
            subscription_revision: candidate.subscription_revision,
            station_generation: candidate.station_generation,
            last_source_revision: candidate.source_revision,
            last_value: candidate.value.clone(),
        },
    );
    Ok(())
}

impl BacnetCovPublisherStateTable {
    pub fn validate(&self) -> Result<(), BacnetCovPublishError> {
        if self.schema_version != BACNET_COV_SCHEMA_VERSION {
            return Err(BacnetCovPublishError::UnsupportedSchemaVersion);
        }
        if self.states.values().any(|state| {
            state.subscription_revision == 0
                || state.station_generation == 0
                || state.last_source_revision == 0
                || !value_is_finite(&state.last_value)
        }) {
            return Err(BacnetCovPublishError::InvalidSourceRevision);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_cov::{
        BacnetCovPropertyReference, BacnetCovSubscribeRequest, BacnetCovSubscriber,
        BacnetCovSubscription,
    };

    fn subscription(increment: Option<f64>, confirmed: bool) -> BacnetCovSubscription {
        BacnetCovSubscription::new(
            BacnetCovSubscribeRequest {
                subscriber: BacnetCovSubscriber {
                    address: "192.0.2.10".into(),
                    port: 47_808,
                    process_id: 7,
                },
                monitored_object: BacnetObjectId {
                    object_type: 2,
                    instance: 5,
                },
                monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
                confirmed_notifications: confirmed,
                lifetime_seconds: 120,
                cov_increment: increment,
            },
            1_000,
            4,
        )
        .unwrap()
    }

    fn source(revision: u64, value: BacnetServerValue) -> BacnetCovSourceSnapshot {
        BacnetCovSourceSnapshot {
            object: BacnetObjectId {
                object_type: 2,
                instance: 5,
            },
            property: BacnetCovPropertyReference::PRESENT_VALUE,
            value,
            source_revision: revision,
            station_generation: 4,
        }
    }

    #[test]
    fn queue_validation_rejects_delivery_for_renewed_subscription_revision() {
        let subscription = subscription(None, true);
        let key = subscription.key();
        let mut subscriptions = BacnetCovSubscriptionTable::default();
        subscriptions.insert(subscription).unwrap();
        let candidate = evaluate_cov_change(
            &subscriptions,
            &BacnetCovPublisherStateTable::default(),
            &source(1, BacnetServerValue::Real(20.0)),
            4,
            2_000,
        )
        .unwrap()
        .remove(0);
        let mut queue = BacnetCovDeliveryQueue::default();
        queue.enqueue(candidate).unwrap();
        assert!(queue.validate_against(&subscriptions).is_ok());

        subscriptions.get_mut(&key).unwrap().revision += 1;
        assert_eq!(
            queue.validate_against(&subscriptions),
            Err(BacnetCovQueueError::StaleCandidate)
        );
    }

    #[test]
    fn first_snapshot_creates_candidate_without_advancing_delivery_state() {
        let mut subscriptions = BacnetCovSubscriptionTable::default();
        let item = subscription(None, true);
        let key = item.key();
        subscriptions.insert(item).unwrap();
        let state = BacnetCovPublisherStateTable::default();
        let snapshot = source(1, BacnetServerValue::Real(20.0));
        let candidates = evaluate_cov_change(&subscriptions, &state, &snapshot, 4, 2_000).unwrap();
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].confirmed_notifications);
        assert_eq!(
            subscriptions
                .get(&key)
                .unwrap()
                .last_delivered_source_revision,
            None
        );
        assert!(state.states.is_empty());
    }

    #[test]
    fn increment_suppresses_small_changes_and_emits_at_threshold() {
        let mut subscriptions = BacnetCovSubscriptionTable::default();
        let item = subscription(Some(0.5), false);
        let key = item.key();
        subscriptions.insert(item).unwrap();
        let mut state = BacnetCovPublisherStateTable::default();
        let first = source(1, BacnetServerValue::Real(20.0));
        let candidate = evaluate_cov_change(&subscriptions, &state, &first, 4, 2_000)
            .unwrap()
            .remove(0);
        acknowledge_cov_delivery(&mut subscriptions, &mut state, &candidate, 4).unwrap();

        assert!(evaluate_cov_change(
            &subscriptions,
            &state,
            &source(2, BacnetServerValue::Real(20.25)),
            4,
            2_001
        )
        .unwrap()
        .is_empty());
        assert_eq!(
            evaluate_cov_change(
                &subscriptions,
                &state,
                &source(3, BacnetServerValue::Real(20.5)),
                4,
                2_002
            )
            .unwrap()
            .len(),
            1
        );
        assert_eq!(
            subscriptions
                .get(&key)
                .unwrap()
                .last_delivered_source_revision,
            Some(1)
        );
    }

    #[test]
    fn acknowledged_candidate_advances_baseline_and_duplicate_revision_is_suppressed() {
        let mut subscriptions = BacnetCovSubscriptionTable::default();
        let item = subscription(None, false);
        subscriptions.insert(item).unwrap();
        let mut state = BacnetCovPublisherStateTable::default();
        let candidate = evaluate_cov_change(
            &subscriptions,
            &state,
            &source(1, BacnetServerValue::Boolean(true)),
            4,
            2_000,
        )
        .unwrap()
        .remove(0);
        acknowledge_cov_delivery(&mut subscriptions, &mut state, &candidate, 4).unwrap();
        assert!(evaluate_cov_change(
            &subscriptions,
            &state,
            &source(1, BacnetServerValue::Boolean(false)),
            4,
            2_001
        )
        .unwrap()
        .is_empty());
        assert!(evaluate_cov_change(
            &subscriptions,
            &state,
            &source(2, BacnetServerValue::Boolean(true)),
            4,
            2_002
        )
        .unwrap()
        .is_empty());
        state.validate().unwrap();
    }

    #[test]
    fn stale_candidate_cannot_advance_a_renewed_subscription() {
        let mut subscriptions = BacnetCovSubscriptionTable::default();
        let item = subscription(None, true);
        subscriptions.insert(item.clone()).unwrap();
        let mut state = BacnetCovPublisherStateTable::default();
        let candidate = evaluate_cov_change(
            &subscriptions,
            &state,
            &source(1, BacnetServerValue::Real(1.0)),
            4,
            2_000,
        )
        .unwrap()
        .remove(0);
        let renewed = subscriptions.get_mut(&item.key()).unwrap();
        renewed.renew(1, 2_001, 120, false, None, 4).unwrap();
        assert_eq!(
            acknowledge_cov_delivery(&mut subscriptions, &mut state, &candidate, 4),
            Err(BacnetCovPublishError::UnknownOrStaleSubscription)
        );
        assert!(state.states.is_empty());
    }

    #[test]
    fn stale_station_generation_never_produces_or_accepts_candidates() {
        let mut subscriptions = BacnetCovSubscriptionTable::default();
        subscriptions.insert(subscription(None, false)).unwrap();
        let state = BacnetCovPublisherStateTable::default();
        assert!(evaluate_cov_change(
            &subscriptions,
            &state,
            &source(1, BacnetServerValue::Real(1.0)),
            5,
            2_000
        )
        .unwrap()
        .is_empty());
    }
    fn queued_candidate(
        subscription_key: &str,
        subscriber: BacnetCovSubscriber,
        source_revision: u64,
    ) -> BacnetCovDeliveryCandidate {
        BacnetCovDeliveryCandidate {
            subscription_key: subscription_key.into(),
            subscription_revision: 1,
            station_generation: 4,
            subscriber,
            monitored_object: BacnetObjectId {
                object_type: 2,
                instance: 7,
            },
            monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
            confirmed_notifications: false,
            source_revision,
            value: BacnetServerValue::Real(source_revision as f64),
            time_remaining_seconds: 0,
        }
    }

    #[test]
    fn claimed_delivery_is_retained_until_ack_and_recovered_after_lease_expiry() {
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.77".into(),
            port: 47_808,
            process_id: 9,
        };
        let mut queue = BacnetCovDeliveryQueue::with_capacity(2).unwrap();
        queue
            .enqueue(queued_candidate("sub-lease", subscriber.clone(), 11))
            .unwrap();

        let lease = queue.claim_next(&subscriber, 1_000, 50).unwrap();
        assert_eq!(lease.delivery_id, 1);
        assert_eq!(lease.candidate.source_revision, 11);
        assert_eq!(queue.queued_for(&subscriber), 0);
        assert_eq!(queue.in_flight_len(), 1);
        assert_eq!(queue.requeue_expired(1_049), 0);
        assert_eq!(queue.requeue_expired(1_050), 1);
        assert_eq!(queue.in_flight_len(), 0);
        assert_eq!(queue.queued_for(&subscriber), 1);

        assert!(queue.claim_next(&subscriber, 1_074, 50).is_none());
        let retry = queue.claim_next(&subscriber, 1_075, 50).unwrap();
        assert_ne!(retry.delivery_id, lease.delivery_id);
        assert_eq!(retry.attempt, 2);
        assert_eq!(retry.candidate, lease.candidate);
        assert_eq!(queue.complete(retry.delivery_id), Some(lease.candidate));
        assert_eq!(queue.complete(retry.delivery_id), None);
        queue.validate().unwrap();
    }

    #[test]
    fn failed_delivery_returns_to_front_without_losing_source_revision() {
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.78".into(),
            port: 47_808,
            process_id: 10,
        };
        let mut queue = BacnetCovDeliveryQueue::with_capacity(2).unwrap();
        queue
            .enqueue(queued_candidate("sub-fail", subscriber.clone(), 4))
            .unwrap();
        let lease = queue.claim_next(&subscriber, 2_000, 100).unwrap();
        assert_eq!(
            queue
                .return_failed(lease.delivery_id, 2_000)
                .unwrap()
                .source_revision,
            4
        );
        assert_eq!(queue.in_flight_len(), 0);
        assert_eq!(queue.queued_for(&subscriber), 1);
        assert!(queue.claim_next(&subscriber, 2_024, 100).is_none());
        let retry = queue.claim_next(&subscriber, 2_025, 100).unwrap();
        assert_eq!(retry.attempt, 2);
        assert_eq!(retry.candidate.source_revision, 4);
    }

    #[test]
    fn retry_state_round_trips_and_is_removed_with_stale_generation() {
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.79".into(),
            port: 47_808,
            process_id: 11,
        };
        let mut queue = BacnetCovDeliveryQueue::with_capacity(2).unwrap();
        queue
            .enqueue(queued_candidate("sub-persist", subscriber.clone(), 8))
            .unwrap();
        let lease = queue.claim_next(&subscriber, 3_000, 100).unwrap();
        queue.return_failed(lease.delivery_id, 3_001).unwrap();
        queue.validate().unwrap();

        let encoded = serde_json::to_vec(&queue).unwrap();
        let mut recovered: BacnetCovDeliveryQueue = serde_json::from_slice(&encoded).unwrap();
        recovered.validate().unwrap();
        assert_eq!(recovered.retry_state.len(), 1);
        assert!(recovered.pop_next(&subscriber).is_none());

        assert_eq!(recovered.expire_generation(5), 1);
        assert!(recovered.retry_state.is_empty());
        recovered.validate().unwrap();
    }

    #[test]
    fn serialized_in_flight_delivery_is_recovered_against_new_monotonic_origin() {
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.80".into(),
            port: 47_808,
            process_id: 12,
        };
        let mut queue = BacnetCovDeliveryQueue::with_capacity(2).unwrap();
        queue
            .enqueue(queued_candidate("sub-restart", subscriber.clone(), 9))
            .unwrap();
        let first = queue.claim_next(&subscriber, 10_000, 30_000).unwrap();
        assert_eq!(first.attempt, 1);

        let encoded = serde_json::to_vec(&queue).unwrap();
        let mut recovered: BacnetCovDeliveryQueue = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(recovered.in_flight_len(), 1);
        assert_eq!(recovered.recover_after_restart(7), 1);
        assert_eq!(recovered.in_flight_len(), 0);
        assert_eq!(recovered.queued_for(&subscriber), 1);
        recovered.validate().unwrap();

        // The retry delay is measured from the new process clock, not the
        // stale pre-crash monotonic deadline (10_000 + 30_000).
        assert!(recovered.claim_next(&subscriber, 31, 100).is_none());
        let retry = recovered.claim_next(&subscriber, 32, 100).unwrap();
        assert_eq!(retry.attempt, 2);
        assert_eq!(
            retry.candidate.source_revision,
            first.candidate.source_revision
        );
    }

    #[test]
    fn queue_validation_rejects_reused_delivery_sequence_after_restore() {
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.81".into(),
            port: 47_808,
            process_id: 13,
        };
        let mut queue = BacnetCovDeliveryQueue::with_capacity(2).unwrap();
        queue
            .enqueue(queued_candidate("sub-sequence", subscriber.clone(), 10))
            .unwrap();
        queue.claim_next(&subscriber, 100, 100).unwrap();
        queue.next_delivery_id = 1;
        assert_eq!(queue.validate(), Err(BacnetCovQueueError::InvalidCapacity));
    }

    #[test]
    fn bounded_recipient_queue_coalesces_only_same_subscription() {
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.42".into(),
            port: 47_808,
            process_id: 7,
        };
        let other_endpoint = BacnetCovSubscriber {
            address: "192.0.2.43".into(),
            port: 47_808,
            process_id: 7,
        };
        let mut queue = BacnetCovDeliveryQueue::with_capacity(2).unwrap();
        assert_eq!(
            queue.enqueue(queued_candidate("sub-a", subscriber.clone(), 1)),
            Ok(BacnetCovQueueInsert::Enqueued)
        );
        assert_eq!(
            queue.enqueue(queued_candidate("sub-b", subscriber.clone(), 1)),
            Ok(BacnetCovQueueInsert::Enqueued)
        );
        assert_eq!(
            queue.enqueue(queued_candidate("sub-a", subscriber.clone(), 2)),
            Ok(BacnetCovQueueInsert::Coalesced)
        );
        assert_eq!(
            queue.enqueue(queued_candidate("sub-c", subscriber.clone(), 1)),
            Err(BacnetCovQueueError::Full)
        );
        assert_eq!(
            queue.enqueue(queued_candidate("sub-x", other_endpoint.clone(), 1)),
            Ok(BacnetCovQueueInsert::Enqueued)
        );
        assert_eq!(queue.queued_for(&subscriber), 2);
        assert_eq!(queue.queued_for(&other_endpoint), 1);
        assert_eq!(queue.pop_next(&subscriber).unwrap().source_revision, 2);
        assert_eq!(queue.expire_generation(5), 2);
        assert_eq!(queue.queued_for(&subscriber), 0);
        assert_eq!(queue.queued_for(&other_endpoint), 0);
        queue.validate().unwrap();
    }

    #[test]
    fn terminal_settlement_receipts_survive_serialization_and_are_generation_scoped() {
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.82".into(),
            port: 47_808,
            process_id: 14,
        };
        let mut queue = BacnetCovDeliveryQueue::with_capacity(2).unwrap();
        queue
            .enqueue(queued_candidate("sub-terminal-ok", subscriber.clone(), 11))
            .unwrap();
        let completed = queue.claim_next(&subscriber, 100, 1_000).unwrap();
        assert_eq!(
            queue.complete(completed.delivery_id),
            Some(completed.candidate)
        );
        assert_eq!(
            queue.terminal_outcome(completed.delivery_id),
            Some((4, BacnetCovSettlement::Complete))
        );

        queue
            .enqueue(queued_candidate(
                "sub-terminal-fail",
                subscriber.clone(),
                12,
            ))
            .unwrap();
        let failed = queue.claim_next(&subscriber, 101, 1_000).unwrap();
        queue.return_failed(failed.delivery_id, 102).unwrap();
        assert_eq!(
            queue.terminal_outcome(failed.delivery_id),
            Some((4, BacnetCovSettlement::Failed))
        );

        let encoded = serde_json::to_vec(&queue).unwrap();
        let mut recovered: BacnetCovDeliveryQueue = serde_json::from_slice(&encoded).unwrap();
        recovered.validate().unwrap();
        assert_eq!(
            recovered.terminal_outcome(completed.delivery_id),
            Some((4, BacnetCovSettlement::Complete))
        );
        assert_eq!(
            recovered.terminal_outcome(failed.delivery_id),
            Some((4, BacnetCovSettlement::Failed))
        );
        recovered.expire_generation(6);
        assert_eq!(recovered.terminal_outcome(completed.delivery_id), None);
        assert_eq!(recovered.terminal_outcome(failed.delivery_id), None);
        recovered.validate().unwrap();
    }
}

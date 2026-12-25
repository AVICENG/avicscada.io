//! Rust-owned BACnet Server Change-of-Value subscription registry.
//!
//! Scope is server-side: remote BACnet clients subscribe to AVIC Station values.
//! It is not the client-side registry for AVIC subscribing to remote devices.
//!
//! Niagara archive references: BIBacnetCovSource and BBacnetCovWorker.
//! The archive inventory proves these distinct source/worker surfaces exist;
//! this module defines AVIC-native lifecycle semantics, not Niagara bytecode.
//!
//! Rust owns subscription identity, generation fencing, expiry and delivery
//! eligibility. The BACnet C Worker may encode/send notifications only after
//! receiving an authorized delivery item from Rust. This module does not
//! implement SubscribeCOV APDU dispatch or network notification delivery.

use crate::bacnet_server_contract::BacnetObjectId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BACNET_COV_SCHEMA_VERSION: u16 = 1;
pub const BACNET_PRESENT_VALUE_PROPERTY_ID: u32 = 85;

fn valid_routed_ip_peer(address: &str) -> bool {
    let Some(endpoint) = address.strip_prefix("bip://") else {
        return false;
    };
    let Some((network, peer)) = endpoint.split_once('/') else {
        return false;
    };
    let Ok(network) = network.parse::<u16>() else {
        return false;
    };
    let Some((ip, port)) = peer.rsplit_once(':') else {
        return false;
    };
    if ip.parse::<std::net::Ipv4Addr>().is_err() {
        return false;
    }
    let Ok(port) = port.parse::<u16>() else {
        return false;
    };
    (1..=65_534).contains(&network) && port != 0
}

fn valid_mstp_peer(address: &str) -> bool {
    let Some(endpoint) = address.strip_prefix("mstp://") else {
        return false;
    };
    let Some((network, mac)) = endpoint.split_once('/') else {
        return false;
    };
    if network.is_empty() || mac.is_empty() || mac.contains('/') {
        return false;
    }
    let Ok(network) = network.parse::<u16>() else {
        return false;
    };
    let Ok(mac) = mac.parse::<u8>() else {
        return false;
    };
    (1..=65_534).contains(&network) && mac <= 127
}

fn subscription_key(
    subscriber_address: &str,
    subscriber_port: u16,
    subscriber_process_id: u32,
    object: BacnetObjectId,
    property_id: u32,
    array_index: Option<u32>,
) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        subscriber_address,
        subscriber_port,
        subscriber_process_id,
        object.object_type,
        object.instance,
        match array_index {
            Some(index) => format!("{property_id}:{index}"),
            None => format!("{property_id}:_"),
        }
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovSubscriber {
    /// Canonical BACnet peer identity: IP endpoint, `bip://<network>/<ip>:<port>`, or `mstp://<network>/<mac>`.
    pub address: String,
    /// UDP port for direct BACnet/IP; zero when network/port are embedded in a routed peer key or for MS/TP.
    pub port: u16,
    pub process_id: u32,
}

impl BacnetCovSubscriber {
    fn validate(&self) -> Result<(), BacnetCovError> {
        if self.address.trim().is_empty()
            || self.address.len() > 96
            || self.address.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(BacnetCovError::InvalidSubscriberAddress);
        }
        let valid_ip = self.address.parse::<std::net::IpAddr>().is_ok() && self.port != 0;
        let valid_mstp = self.port == 0 && valid_mstp_peer(&self.address);
        let valid_routed_ip = self.port == 0 && valid_routed_ip_peer(&self.address);
        if !valid_ip && !valid_mstp && !valid_routed_ip {
            return Err(BacnetCovError::InvalidSubscriberAddress);
        }
        Ok(())
    }
}

/// Identifies a property monitored by SubscribeCOVProperty. A missing array
/// index means the whole property; the property ID remains explicit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovPropertyReference {
    pub property_id: u32,
    pub array_index: Option<u32>,
}

impl BacnetCovPropertyReference {
    pub const PRESENT_VALUE: Self = Self {
        property_id: BACNET_PRESENT_VALUE_PROPERTY_ID,
        array_index: None,
    };
}

/// Validated input fields for a new SubscribeCOV/SubscribeCOVProperty record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovSubscribeRequest {
    pub subscriber: BacnetCovSubscriber,
    pub monitored_object: BacnetObjectId,
    pub monitored_property: BacnetCovPropertyReference,
    pub confirmed_notifications: bool,
    pub lifetime_seconds: u32,
    pub cov_increment: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovSubscription {
    pub subscriber: BacnetCovSubscriber,
    pub monitored_object: BacnetObjectId,
    pub monitored_property: BacnetCovPropertyReference,
    pub confirmed_notifications: bool,
    /// BACnet lifetime in seconds. Zero means no finite expiry.
    pub lifetime_seconds: u32,
    /// Monotonic clock sample at creation/renewal; never a wall-clock timestamp.
    pub renewed_at_monotonic_ms: u64,
    pub expires_at_monotonic_ms: Option<u64>,
    /// Station/server generation that authorized this subscription.
    pub station_generation: u64,
    /// Incremented on each successful renewal; used for optimistic fencing.
    pub revision: u64,
    /// Last source revision successfully handed to the delivery layer.
    pub last_delivered_source_revision: Option<u64>,
    /// Optional BACnet COV increment for numeric monitored properties.
    pub cov_increment: Option<f64>,
}

impl BacnetCovSubscription {
    pub fn new(
        request: BacnetCovSubscribeRequest,
        now_monotonic_ms: u64,
        station_generation: u64,
    ) -> Result<Self, BacnetCovError> {
        let BacnetCovSubscribeRequest {
            subscriber,
            monitored_object,
            monitored_property,
            confirmed_notifications,
            lifetime_seconds,
            cov_increment,
        } = request;
        subscriber.validate()?;
        monitored_object
            .validate()
            .map_err(|_| BacnetCovError::InvalidMonitoredObject)?;
        if station_generation == 0 {
            return Err(BacnetCovError::InvalidStationGeneration);
        }
        if lifetime_seconds > i32::MAX as u32 {
            return Err(BacnetCovError::InvalidLifetime);
        }
        if cov_increment.is_some_and(|value| !value.is_finite() || value < 0.0) {
            return Err(BacnetCovError::InvalidCovIncrement);
        }
        let expires_at_monotonic_ms = expiry(now_monotonic_ms, lifetime_seconds)?;
        Ok(Self {
            subscriber,
            monitored_object,
            monitored_property,
            confirmed_notifications,
            lifetime_seconds,
            renewed_at_monotonic_ms: now_monotonic_ms,
            expires_at_monotonic_ms,
            station_generation,
            revision: 1,
            last_delivered_source_revision: None,
            cov_increment,
        })
    }

    pub fn is_expired_at(&self, now_monotonic_ms: u64) -> bool {
        self.expires_at_monotonic_ms
            .is_some_and(|deadline| now_monotonic_ms >= deadline)
    }

    pub fn key(&self) -> String {
        subscription_key(
            &self.subscriber.address,
            self.subscriber.port,
            self.subscriber.process_id,
            self.monitored_object,
            self.monitored_property.property_id,
            self.monitored_property.array_index,
        )
    }

    pub fn renew(
        &mut self,
        expected_revision: u64,
        now_monotonic_ms: u64,
        lifetime_seconds: u32,
        confirmed_notifications: bool,
        cov_increment: Option<f64>,
        station_generation: u64,
    ) -> Result<u64, BacnetCovError> {
        if self.revision != expected_revision {
            return Err(BacnetCovError::RevisionConflict);
        }
        if self.station_generation != station_generation {
            return Err(BacnetCovError::StaleStationGeneration);
        }
        if lifetime_seconds > i32::MAX as u32 {
            return Err(BacnetCovError::InvalidLifetime);
        }
        if cov_increment.is_some_and(|value| !value.is_finite() || value < 0.0) {
            return Err(BacnetCovError::InvalidCovIncrement);
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetCovError::RevisionExhausted)?;
        let next_expiry = expiry(now_monotonic_ms, lifetime_seconds)?;
        self.lifetime_seconds = lifetime_seconds;
        self.confirmed_notifications = confirmed_notifications;
        self.cov_increment = cov_increment;
        self.renewed_at_monotonic_ms = now_monotonic_ms;
        self.expires_at_monotonic_ms = next_expiry;
        self.revision = next_revision;
        Ok(next_revision)
    }
}

fn expiry(now_ms: u64, lifetime_seconds: u32) -> Result<Option<u64>, BacnetCovError> {
    if lifetime_seconds > i32::MAX as u32 {
        return Err(BacnetCovError::InvalidLifetime);
    }
    if lifetime_seconds == 0 {
        return Ok(None);
    }
    let duration_ms = u64::from(lifetime_seconds)
        .checked_mul(1_000)
        .ok_or(BacnetCovError::ExpiryOverflow)?;
    Ok(Some(
        now_ms
            .checked_add(duration_ms)
            .ok_or(BacnetCovError::ExpiryOverflow)?,
    ))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovSubscriptionTable {
    pub schema_version: u16,
    pub subscriptions: BTreeMap<String, BacnetCovSubscription>,
}

impl Default for BacnetCovSubscriptionTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_COV_SCHEMA_VERSION,
            subscriptions: BTreeMap::new(),
        }
    }
}

impl BacnetCovSubscriptionTable {
    pub fn insert(&mut self, subscription: BacnetCovSubscription) -> Result<(), BacnetCovError> {
        let key = subscription.key();
        if self.subscriptions.contains_key(&key) {
            return Err(BacnetCovError::DuplicateSubscription);
        }
        self.subscriptions.insert(key, subscription);
        Ok(())
    }

    pub fn get(&self, key: &str) -> Option<&BacnetCovSubscription> {
        self.subscriptions.get(key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut BacnetCovSubscription> {
        self.subscriptions.get_mut(key)
    }

    pub fn cancel(
        &mut self,
        key: &str,
        expected_revision: u64,
        station_generation: u64,
    ) -> Result<BacnetCovSubscription, BacnetCovError> {
        let current = self
            .subscriptions
            .get(key)
            .ok_or(BacnetCovError::UnknownSubscription)?;
        if current.revision != expected_revision {
            return Err(BacnetCovError::RevisionConflict);
        }
        if current.station_generation != station_generation {
            return Err(BacnetCovError::StaleStationGeneration);
        }
        self.subscriptions
            .remove(key)
            .ok_or(BacnetCovError::UnknownSubscription)
    }

    /// Remove subscriptions whose finite lifetime has elapsed. The caller
    /// supplies a monotonic timestamp; wall-clock changes cannot extend leases.
    pub fn expire_due(&mut self, now_monotonic_ms: u64) -> Vec<BacnetCovSubscription> {
        let expired_keys: Vec<String> = self
            .subscriptions
            .iter()
            .filter(|(_, subscription)| subscription.is_expired_at(now_monotonic_ms))
            .map(|(key, _)| key.clone())
            .collect();
        expired_keys
            .into_iter()
            .filter_map(|key| self.subscriptions.remove(&key))
            .collect()
    }

    pub fn invalidate_generation(&mut self, active_generation: u64) -> Vec<BacnetCovSubscription> {
        let stale_keys: Vec<String> = self
            .subscriptions
            .iter()
            .filter(|(_, subscription)| subscription.station_generation != active_generation)
            .map(|(key, _)| key.clone())
            .collect();
        stale_keys
            .into_iter()
            .filter_map(|key| self.subscriptions.remove(&key))
            .collect()
    }

    pub fn validate(&self) -> Result<(), BacnetCovError> {
        if self.schema_version != BACNET_COV_SCHEMA_VERSION {
            return Err(BacnetCovError::UnsupportedSchemaVersion);
        }
        for (key, subscription) in &self.subscriptions {
            subscription.subscriber.validate()?;
            subscription
                .monitored_object
                .validate()
                .map_err(|_| BacnetCovError::InvalidMonitoredObject)?;
            if subscription.station_generation == 0 || subscription.revision == 0 {
                return Err(BacnetCovError::InvalidStationGeneration);
            }
            if subscription
                .cov_increment
                .is_some_and(|value| !value.is_finite() || value < 0.0)
            {
                return Err(BacnetCovError::InvalidCovIncrement);
            }
            let maximum_expiry = expiry(
                subscription.renewed_at_monotonic_ms,
                subscription.lifetime_seconds,
            )?;
            let expiry_is_valid = match (
                maximum_expiry,
                subscription.expires_at_monotonic_ms,
            ) {
                (None, None) => true,
                (Some(maximum), Some(actual)) => {
                    actual >= subscription.renewed_at_monotonic_ms && actual <= maximum
                }
                _ => false,
            };
            if !expiry_is_valid {
                return Err(BacnetCovError::ExpiryMismatch);
            }
            if key != &subscription.key() {
                return Err(BacnetCovError::SubscriptionKeyMismatch);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetCovError {
    InvalidSubscriberAddress,
    InvalidMonitoredObject,
    InvalidStationGeneration,
    InvalidCovIncrement,
    InvalidLifetime,
    ExpiryOverflow,
    ExpiryMismatch,
    DuplicateSubscription,
    UnknownSubscription,
    RevisionConflict,
    RevisionExhausted,
    StaleStationGeneration,
    SubscriptionKeyMismatch,
    UnsupportedSchemaVersion,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subscription(lifetime: u32) -> BacnetCovSubscription {
        BacnetCovSubscription::new(
            BacnetCovSubscribeRequest {
                subscriber: BacnetCovSubscriber {
                    address: "192.0.2.42".into(),
                    port: 47_808,
                    process_id: 7,
                },
                monitored_object: BacnetObjectId {
                    object_type: 2,
                    instance: 9,
                },
                monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
                confirmed_notifications: true,
                lifetime_seconds: lifetime,
                cov_increment: Some(0.25),
            },
            10_000,
            3,
        )
        .unwrap()
    }

    #[test]
    fn subscriber_requires_a_valid_ip_endpoint_and_nonzero_port() {
        let mut subscriber = BacnetCovSubscriber {
            address: "not-an-ip".into(),
            port: 47_808,
            process_id: 7,
        };
        assert_eq!(
            subscriber.validate(),
            Err(BacnetCovError::InvalidSubscriberAddress)
        );
        subscriber.address = "192.0.2.42".into();
        subscriber.port = 0;
        assert_eq!(
            subscriber.validate(),
            Err(BacnetCovError::InvalidSubscriberAddress)
        );
    }

    #[test]
    fn subscriber_accepts_routed_bacnet_ip_peer_without_separate_port() {
        let subscriber = BacnetCovSubscriber {
            address: "bip://2001/192.0.2.42:47808".into(),
            port: 0,
            process_id: 7,
        };
        subscriber.validate().unwrap();
    }

    #[test]
    fn subscriber_accepts_canonical_mstp_peer_without_udp_port() {
        let subscriber = BacnetCovSubscriber {
            address: "mstp://2001/42".into(),
            port: 0,
            process_id: 7,
        };
        subscriber.validate().unwrap();
    }

    #[test]
    fn subscriber_rejects_invalid_mstp_network_mac_or_udp_port() {
        let mut subscriber = BacnetCovSubscriber {
            address: "mstp://0/42".into(),
            port: 0,
            process_id: 7,
        };
        for address in [
            "mstp://0/42",
            "mstp://65535/42",
            "mstp://2001/128",
            "mstp://2001/-1",
            "mstp://2001/42/extra",
        ] {
            subscriber.address = address.into();
            assert_eq!(
                subscriber.validate(),
                Err(BacnetCovError::InvalidSubscriberAddress)
            );
        }
        subscriber.address = "mstp://2001/42".into();
        subscriber.port = 47808;
        assert_eq!(
            subscriber.validate(),
            Err(BacnetCovError::InvalidSubscriberAddress)
        );
    }

    #[test]
    fn subscription_key_separates_subscribers_objects_and_properties() {
        let first = subscription(30);
        let mut second = first.clone();
        second.subscriber.process_id = 8;
        assert_ne!(first.key(), second.key());
        second = first.clone();
        second.subscriber.address = "192.0.2.43".into();
        assert_ne!(first.key(), second.key());
        second = first.clone();
        second.subscriber.port = 47_809;
        assert_ne!(first.key(), second.key());
        second = first.clone();
        second.monitored_property.property_id = 111;
        assert_ne!(first.key(), second.key());
    }

    #[test]
    fn finite_lifetime_uses_monotonic_expiry_and_zero_is_indefinite() {
        let finite = subscription(30);
        assert_eq!(finite.expires_at_monotonic_ms, Some(40_000));
        assert!(!finite.is_expired_at(39_999));
        assert!(finite.is_expired_at(40_000));
        let indefinite = subscription(0);
        assert_eq!(indefinite.expires_at_monotonic_ms, None);
        assert!(!indefinite.is_expired_at(u64::MAX));
    }

    #[test]
    fn table_accepts_restart_rebased_remaining_lifetime_but_never_extension() {
        let mut table = BacnetCovSubscriptionTable::default();
        let item = subscription(30);
        let key = item.key();
        table.insert(item).unwrap();
        let rebased = table.get_mut(&key).unwrap();
        rebased.renewed_at_monotonic_ms = 20_000;
        // The store rebases the monotonic origin and subtracts downtime.
        // Remaining lifetime may be shorter than the original 30 seconds.
        rebased.expires_at_monotonic_ms = Some(29_500);
        assert!(table.validate().is_ok());

        table.get_mut(&key).unwrap().expires_at_monotonic_ms = Some(50_001);
        assert_eq!(table.validate(), Err(BacnetCovError::ExpiryMismatch));
        table.get_mut(&key).unwrap().expires_at_monotonic_ms = Some(19_999);
        assert_eq!(table.validate(), Err(BacnetCovError::ExpiryMismatch));
    }

    #[test]
    fn table_rejects_duplicate_and_expires_only_due_subscriptions() {
        let mut table = BacnetCovSubscriptionTable::default();
        let item = subscription(30);
        let key = item.key();
        table.insert(item.clone()).unwrap();
        assert_eq!(
            table.insert(item),
            Err(BacnetCovError::DuplicateSubscription)
        );
        assert!(table.expire_due(39_999).is_empty());
        assert_eq!(table.expire_due(40_000), vec![subscription(30)]);
        assert!(table.get(&key).is_none());
    }

    #[test]
    fn renewal_is_revision_and_generation_fenced_and_atomic() {
        let mut item = subscription(30);
        assert_eq!(
            item.renew(0, 20_000, 60, false, None, 3),
            Err(BacnetCovError::RevisionConflict)
        );
        assert_eq!(
            item.renew(1, 20_000, 60, false, None, 4),
            Err(BacnetCovError::StaleStationGeneration)
        );
        assert_eq!(item.expires_at_monotonic_ms, Some(40_000));
        assert_eq!(item.renew(1, 20_000, 60, true, Some(0.5), 3), Ok(2));
        assert_eq!(item.expires_at_monotonic_ms, Some(80_000));
        assert!(item.confirmed_notifications);
        assert_eq!(item.cov_increment, Some(0.5));
        assert_eq!(
            item.renew(2, 20_000, i32::MAX as u32 + 1, false, None, 3),
            Err(BacnetCovError::InvalidLifetime)
        );
    }

    #[test]
    fn cancel_requires_matching_revision_and_station_generation() {
        let mut table = BacnetCovSubscriptionTable::default();
        let item = subscription(0);
        let key = item.key();
        table.insert(item).unwrap();
        assert_eq!(
            table.cancel(&key, 1, 4),
            Err(BacnetCovError::StaleStationGeneration)
        );
        assert_eq!(
            table.cancel(&key, 2, 3),
            Err(BacnetCovError::RevisionConflict)
        );
        assert!(table.cancel(&key, 1, 3).is_ok());
    }

    #[test]
    fn generation_change_invalidates_old_subscriptions() {
        let mut table = BacnetCovSubscriptionTable::default();
        table.insert(subscription(0)).unwrap();
        let removed = table.invalidate_generation(4);
        assert_eq!(removed.len(), 1);
        assert!(table.subscriptions.is_empty());
    }

    #[test]
    fn invalid_increment_and_expiry_overflow_are_rejected() {
        assert_eq!(
            BacnetCovSubscription::new(
                BacnetCovSubscribeRequest {
                    subscriber: BacnetCovSubscriber {
                        address: "192.0.2.1".into(),
                        port: 47_808,
                        process_id: 1,
                    },
                    monitored_object: BacnetObjectId {
                        object_type: 2,
                        instance: 1,
                    },
                    monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
                    confirmed_notifications: false,
                    lifetime_seconds: 1,
                    cov_increment: Some(f64::NAN),
                },
                0,
                1,
            ),
            Err(BacnetCovError::InvalidCovIncrement)
        );
        assert_eq!(
            expiry(u64::MAX - 500, 1),
            Err(BacnetCovError::ExpiryOverflow)
        );
    }

    #[test]
    fn table_round_trips_json_and_validates_stable_keys() {
        let mut table = BacnetCovSubscriptionTable::default();
        table.insert(subscription(120)).unwrap();
        table.validate().unwrap();
        let encoded = serde_json::to_string(&table).unwrap();
        let decoded: BacnetCovSubscriptionTable = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, table);
    }
}

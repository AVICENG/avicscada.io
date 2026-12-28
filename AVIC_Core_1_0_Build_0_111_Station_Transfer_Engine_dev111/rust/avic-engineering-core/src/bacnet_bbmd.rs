//! Niagara BBroadcastDistributionTable / ForeignDeviceTable contracts.
//!
//! Ported from bacnet-rt.jar: BBdtEntry, BFdtEntry,
//! BBroadcastDistributionTable, BForeignDeviceTable and
//! BForeignDeviceRegistration. Rust owns configuration, validation, expiry,
//! registration lifecycle and forwarding decisions. The BACnet/IP Worker owns
//! BVLL encoding, UDP I/O and network transmission.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

pub const BACNET_BBMD_SCHEMA_VERSION: u16 = 1;
pub const BACNET_BBMD_MAX_BDT_ENTRIES: usize = 1_024;
pub const BACNET_BBMD_MAX_FDT_ENTRIES: usize = 4_096;
pub const BACNET_FDT_MAX_TTL_SECONDS: u32 = u16::MAX as u32;
/// Niagara BForeignDeviceTable keeps a 30-second purge grace after TTL.
pub const BACNET_FDT_PURGE_GRACE_SECONDS: u32 = 30;
/// Niagara BForeignDeviceRegistration renews at max(lifetime - 30s, 30s).
pub const BACNET_FDT_RENEW_OVERLAP_SECONDS: u32 = 30;
/// Bound the wait for the BBMD's BVLC-Result before retrying registration.
pub const BACNET_BVLL_RESULT_TIMEOUT_SECONDS: u64 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetIpEndpoint {
    pub address: Ipv4Addr,
    pub port: u16,
}

impl BacnetIpEndpoint {
    pub fn validate(self) -> Result<Self, BacnetBbmdError> {
        if self.port == 0
            || self.address.is_unspecified()
            || self.address.is_multicast()
            || self.address == Ipv4Addr::BROADCAST
        {
            return Err(BacnetBbmdError::InvalidEndpoint);
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetBdtEntry {
    /// BBMD peer's unicast IPv4 address and BACnet/IP UDP port.
    pub endpoint: BacnetIpEndpoint,
    /// Broadcast distribution mask supplied by the peer.
    pub broadcast_mask: Ipv4Addr,
}

impl BacnetBdtEntry {
    pub fn validate(self) -> Result<Self, BacnetBbmdError> {
        self.endpoint.validate()?;
        let mask = u32::from(self.broadcast_mask);
        // A directed-broadcast subnet needs at least one network bit. A zero
        // mask would turn every peer into 255.255.255.255 and is not a usable
        // BDT subnet; /31 and /32 are rejected by the host-part check below.
        if mask == 0 {
            return Err(BacnetBbmdError::InvalidBroadcastMask);
        }
        // A subnet mask must be a contiguous run of one bits followed by zeroes.
        let inverse = !mask;
        if inverse & inverse.wrapping_add(1) != 0 {
            return Err(BacnetBbmdError::InvalidBroadcastMask);
        }
        let address = u32::from(self.endpoint.address);
        let host = address & !mask;
        if host == 0 || host == !mask {
            return Err(BacnetBbmdError::InvalidBdtAddress);
        }
        Ok(self)
    }

    pub fn directed_broadcast(self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.endpoint.address) | !u32::from(self.broadcast_mask))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetFdtEntry {
    pub endpoint: BacnetIpEndpoint,
    pub time_to_live_seconds: u32,
    /// Absolute Unix time in seconds, assigned by the Station owner.
    pub expires_at_unix_seconds: u64,
}

impl BacnetFdtEntry {
    pub fn validate(&self) -> Result<(), BacnetBbmdError> {
        self.endpoint.validate()?;
        if !(1..=BACNET_FDT_MAX_TTL_SECONDS).contains(&self.time_to_live_seconds)
            || self.expires_at_unix_seconds == 0
        {
            return Err(BacnetBbmdError::InvalidFdtEntry);
        }
        Ok(())
    }

    pub fn is_expired_at(&self, now_unix_seconds: u64) -> bool {
        now_unix_seconds >= self.expires_at_unix_seconds
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetBdt {
    pub schema_version: u16,
    pub revision: u64,
    pub entries: Vec<BacnetBdtEntry>,
}

impl Default for BacnetBdt {
    fn default() -> Self {
        Self {
            schema_version: BACNET_BBMD_SCHEMA_VERSION,
            revision: 1,
            entries: Vec::new(),
        }
    }
}

impl BacnetBdt {
    pub fn validate(&self) -> Result<(), BacnetBbmdError> {
        if self.schema_version != BACNET_BBMD_SCHEMA_VERSION
            || self.revision == 0
            || self.entries.len() > BACNET_BBMD_MAX_BDT_ENTRIES
        {
            return Err(BacnetBbmdError::InvalidBdt);
        }
        let mut endpoints = std::collections::BTreeSet::new();
        for entry in &self.entries {
            entry.validate()?;
            if !endpoints.insert(entry.endpoint) {
                return Err(BacnetBbmdError::DuplicateBdtPeer);
            }
        }
        Ok(())
    }

    /// Replace the complete BDT as one Station transaction. The caller
    /// supplies the revision it edited; stale engineering sessions cannot
    /// overwrite a newer table. Validation occurs before mutating live state.
    pub fn replace_entries(
        &mut self,
        expected_revision: u64,
        entries: Vec<BacnetBdtEntry>,
    ) -> Result<(), BacnetBbmdError> {
        if expected_revision != self.revision {
            return Err(BacnetBbmdError::RevisionConflict);
        }
        let candidate = Self {
            schema_version: self.schema_version,
            revision: self.revision,
            entries,
        };
        candidate.validate()?;
        if candidate.entries == self.entries {
            return Ok(());
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        self.entries = candidate.entries;
        self.revision = next_revision;
        Ok(())
    }

    /// Return a stable, sorted engineering view of BDT peers.
    pub fn ordered_entries(&self) -> Result<Vec<BacnetBdtEntry>, BacnetBbmdError> {
        self.validate()?;
        let mut entries = self.entries.clone();
        entries.sort_by_key(|entry| entry.endpoint);
        Ok(entries)
    }

    pub fn upsert(&mut self, entry: BacnetBdtEntry) -> Result<(), BacnetBbmdError> {
        let entry = entry.validate()?;
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|item| item.endpoint == entry.endpoint)
        {
            if *existing != entry {
                let next_revision = self
                    .revision
                    .checked_add(1)
                    .ok_or(BacnetBbmdError::RevisionExhausted)?;
                *existing = entry;
                self.revision = next_revision;
            }
            return Ok(());
        }
        if self.entries.len() >= BACNET_BBMD_MAX_BDT_ENTRIES {
            return Err(BacnetBbmdError::BdtCapacity);
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        self.entries.push(entry);
        self.entries.sort_by_key(|item| item.endpoint);
        self.revision = next_revision;
        Ok(())
    }

    /// Apply a Niagara BDT editor's multi-row add/update as one optimistic
    /// Station transaction. Duplicate endpoints in the submitted edit are
    /// rejected, every row is validated before mutation, and the revision is
    /// advanced once regardless of the number of changed peers.
    pub fn upsert_many(
        &mut self,
        expected_revision: u64,
        entries: &[BacnetBdtEntry],
    ) -> Result<Vec<BacnetIpEndpoint>, BacnetBbmdError> {
        if expected_revision != self.revision {
            return Err(BacnetBbmdError::RevisionConflict);
        }
        let mut requested = BTreeSet::new();
        for entry in entries {
            entry.validate()?;
            if !requested.insert(entry.endpoint) {
                return Err(BacnetBbmdError::DuplicateBdtPeer);
            }
        }
        let mut candidate = self.clone();
        let mut changed = Vec::new();
        for entry in entries {
            match candidate
                .entries
                .iter_mut()
                .find(|row| row.endpoint == entry.endpoint)
            {
                Some(existing) if existing != entry => {
                    *existing = *entry;
                    changed.push(entry.endpoint);
                }
                Some(_) => {}
                None => {
                    if candidate.entries.len() >= BACNET_BBMD_MAX_BDT_ENTRIES {
                        return Err(BacnetBbmdError::BdtCapacity);
                    }
                    candidate.entries.push(*entry);
                    changed.push(entry.endpoint);
                }
            }
        }
        if changed.is_empty() {
            return Ok(changed);
        }
        candidate.entries.sort_by_key(|entry| entry.endpoint);
        candidate.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        candidate.validate()?;
        *self = candidate;
        changed.sort();
        Ok(changed)
    }

    pub fn remove(&mut self, endpoint: BacnetIpEndpoint) -> Result<bool, BacnetBbmdError> {
        let before = self.entries.len();
        if self.entries.iter().any(|entry| entry.endpoint == endpoint) {
            let next_revision = self
                .revision
                .checked_add(1)
                .ok_or(BacnetBbmdError::RevisionExhausted)?;
            self.entries.retain(|entry| entry.endpoint != endpoint);
            self.revision = next_revision;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Remove several BDT peers as one optimistic Station edit. This mirrors
    /// Niagara's table-level delete action: stale editors and duplicate rows
    /// are rejected before the live table changes, and one batch increments
    /// the table revision exactly once.
    pub fn remove_many(
        &mut self,
        expected_revision: u64,
        endpoints: &[BacnetIpEndpoint],
    ) -> Result<Vec<BacnetIpEndpoint>, BacnetBbmdError> {
        if expected_revision != self.revision {
            return Err(BacnetBbmdError::RevisionConflict);
        }
        let mut requested = BTreeSet::new();
        for endpoint in endpoints {
            endpoint.validate()?;
            if !requested.insert(*endpoint) {
                return Err(BacnetBbmdError::DuplicateBdtPeer);
            }
        }
        let removed: Vec<_> = requested
            .into_iter()
            .filter(|endpoint| self.entries.iter().any(|entry| entry.endpoint == *endpoint))
            .collect();
        if removed.is_empty() {
            return Ok(removed);
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        self.entries
            .retain(|entry| !removed.contains(&entry.endpoint));
        self.revision = next_revision;
        Ok(removed)
    }

    fn bump_revision(&mut self) -> Result<(), BacnetBbmdError> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetFdt {
    pub schema_version: u16,
    pub revision: u64,
    /// Keyed by endpoint so a renewal replaces, rather than duplicates, a registration.
    pub entries: BTreeMap<BacnetIpEndpoint, BacnetFdtEntry>,
}

impl Default for BacnetFdt {
    fn default() -> Self {
        Self {
            schema_version: BACNET_BBMD_SCHEMA_VERSION,
            revision: 1,
            entries: BTreeMap::new(),
        }
    }
}

impl BacnetFdt {
    pub fn validate(&self) -> Result<(), BacnetBbmdError> {
        if self.schema_version != BACNET_BBMD_SCHEMA_VERSION
            || self.revision == 0
            || self.entries.len() > BACNET_BBMD_MAX_FDT_ENTRIES
        {
            return Err(BacnetBbmdError::InvalidFdt);
        }
        for (endpoint, entry) in &self.entries {
            entry.validate()?;
            if endpoint != &entry.endpoint {
                return Err(BacnetBbmdError::FdtKeyMismatch);
            }
        }
        Ok(())
    }

    /// Replace the complete FDT as one optimistic Station transaction.
    /// The caller edits a stable snapshot; stale editors cannot overwrite a
    /// newer registration/renewal, and duplicate endpoints are rejected
    /// before the live table is changed.
    pub fn replace_entries(
        &mut self,
        expected_revision: u64,
        entries: Vec<BacnetFdtEntry>,
    ) -> Result<(), BacnetBbmdError> {
        if expected_revision != self.revision {
            return Err(BacnetBbmdError::RevisionConflict);
        }
        if entries.len() > BACNET_BBMD_MAX_FDT_ENTRIES {
            return Err(BacnetBbmdError::FdtCapacity);
        }
        let mut candidate = BTreeMap::new();
        for entry in entries {
            entry.validate()?;
            if candidate.insert(entry.endpoint, entry).is_some() {
                return Err(BacnetBbmdError::DuplicateFdtEndpoint);
            }
        }
        let next = Self {
            schema_version: self.schema_version,
            revision: self.revision,
            entries: candidate,
        };
        next.validate()?;
        if next.entries == self.entries {
            return Ok(());
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        self.entries = next.entries;
        self.revision = revision;
        Ok(())
    }

    /// BVLL Register-Foreign-Device admission. A registration refreshes the
    /// existing endpoint and its expiry; it never creates duplicate FDT rows.
    pub fn register(
        &mut self,
        endpoint: BacnetIpEndpoint,
        ttl_seconds: u32,
        now_unix_seconds: u64,
    ) -> Result<&BacnetFdtEntry, BacnetBbmdError> {
        endpoint.validate()?;
        if !(1..=BACNET_FDT_MAX_TTL_SECONDS).contains(&ttl_seconds) || now_unix_seconds == 0 {
            return Err(BacnetBbmdError::InvalidRegistration);
        }
        if !self.entries.contains_key(&endpoint)
            && self.entries.len() >= BACNET_BBMD_MAX_FDT_ENTRIES
        {
            return Err(BacnetBbmdError::FdtCapacity);
        }
        let effective_ttl = ttl_seconds
            .saturating_add(BACNET_FDT_PURGE_GRACE_SECONDS)
            .min(BACNET_FDT_MAX_TTL_SECONDS);
        let expires_at = now_unix_seconds
            .checked_add(u64::from(effective_ttl))
            .ok_or(BacnetBbmdError::TimeOverflow)?;
        let next = BacnetFdtEntry {
            endpoint,
            time_to_live_seconds: ttl_seconds,
            expires_at_unix_seconds: expires_at,
        };
        let changed = self.entries.get(&endpoint) != Some(&next);
        let next_revision = if changed {
            Some(
                self.revision
                    .checked_add(1)
                    .ok_or(BacnetBbmdError::RevisionExhausted)?,
            )
        } else {
            None
        };
        self.entries.insert(endpoint, next);
        if let Some(revision) = next_revision {
            self.revision = revision;
        }
        self.entries
            .get(&endpoint)
            .ok_or(BacnetBbmdError::InvalidFdt)
    }

    /// Apply a set of foreign-device lease updates atomically. This is
    /// intended for Station-side FDT reconciliation/import, not for accepting
    /// unauthenticated BVLL registrations (those use register()).
    pub fn register_many(
        &mut self,
        expected_revision: u64,
        registrations: &[(BacnetIpEndpoint, u32)],
        now_unix_seconds: u64,
    ) -> Result<Vec<BacnetIpEndpoint>, BacnetBbmdError> {
        if expected_revision != self.revision {
            return Err(BacnetBbmdError::RevisionConflict);
        }
        if now_unix_seconds == 0 {
            return Err(BacnetBbmdError::InvalidRegistration);
        }
        let mut requested = BTreeSet::new();
        let mut candidate = self.clone();
        let mut changed = Vec::new();
        for (endpoint, ttl_seconds) in registrations {
            endpoint.validate()?;
            if !(1..=BACNET_FDT_MAX_TTL_SECONDS).contains(ttl_seconds) {
                return Err(BacnetBbmdError::InvalidRegistration);
            }
            if !requested.insert(*endpoint) {
                return Err(BacnetBbmdError::DuplicateFdtEndpoint);
            }
            let effective_ttl = ttl_seconds
                .saturating_add(BACNET_FDT_PURGE_GRACE_SECONDS)
                .min(BACNET_FDT_MAX_TTL_SECONDS);
            let expires_at = now_unix_seconds
                .checked_add(u64::from(effective_ttl))
                .ok_or(BacnetBbmdError::TimeOverflow)?;
            let entry = BacnetFdtEntry {
                endpoint: *endpoint,
                time_to_live_seconds: *ttl_seconds,
                expires_at_unix_seconds: expires_at,
            };
            if candidate.entries.get(endpoint) != Some(&entry) {
                candidate.entries.insert(*endpoint, entry);
                changed.push(*endpoint);
            }
        }
        if candidate.entries.len() > BACNET_BBMD_MAX_FDT_ENTRIES {
            return Err(BacnetBbmdError::FdtCapacity);
        }
        if changed.is_empty() {
            return Ok(changed);
        }
        candidate.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        candidate.validate()?;
        *self = candidate;
        changed.sort();
        Ok(changed)
    }

    /// Restore a persisted FDT snapshot after process restart. Expired
    /// registrations are discarded before the snapshot becomes live; an
    /// invalid or oversized snapshot is rejected without partial mutation.
    pub fn restore_snapshot(
        &mut self,
        snapshot: BacnetFdt,
        now_unix_seconds: u64,
    ) -> Result<Vec<BacnetIpEndpoint>, BacnetBbmdError> {
        if now_unix_seconds == 0 {
            return Err(BacnetBbmdError::InvalidFdt);
        }
        snapshot.validate()?;
        let mut candidate = snapshot;
        let expired = candidate.purge_expired(now_unix_seconds)?;
        *self = candidate;
        Ok(expired)
    }

    /// Return active registrations in endpoint order for deterministic
    /// diagnostics, persistence and BBMD management responses.
    pub fn active_entries(
        &self,
        now_unix_seconds: u64,
    ) -> Result<Vec<BacnetFdtEntry>, BacnetBbmdError> {
        self.validate()?;
        if now_unix_seconds == 0 {
            return Err(BacnetBbmdError::InvalidFdt);
        }
        Ok(self
            .entries
            .values()
            .filter(|entry| !entry.is_expired_at(now_unix_seconds))
            .cloned()
            .collect())
    }

    pub fn unregister(&mut self, endpoint: BacnetIpEndpoint) -> Result<bool, BacnetBbmdError> {
        if self.entries.contains_key(&endpoint) {
            let next_revision = self
                .revision
                .checked_add(1)
                .ok_or(BacnetBbmdError::RevisionExhausted)?;
            self.entries.remove(&endpoint);
            self.revision = next_revision;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Remove a set of foreign-device registrations as one Station edit.
    /// The caller must present the FDT revision it inspected; duplicate or
    /// invalid endpoints fail before mutation, and one successful batch bumps
    /// the table revision exactly once.
    pub fn unregister_many(
        &mut self,
        expected_revision: u64,
        endpoints: &[BacnetIpEndpoint],
    ) -> Result<Vec<BacnetIpEndpoint>, BacnetBbmdError> {
        if expected_revision != self.revision {
            return Err(BacnetBbmdError::RevisionConflict);
        }
        let mut requested = BTreeSet::new();
        for endpoint in endpoints {
            endpoint.validate()?;
            if !requested.insert(*endpoint) {
                return Err(BacnetBbmdError::DuplicateFdtEndpoint);
            }
        }
        let removed: Vec<_> = requested
            .into_iter()
            .filter(|endpoint| self.entries.contains_key(endpoint))
            .collect();
        if removed.is_empty() {
            return Ok(removed);
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        for endpoint in &removed {
            self.entries.remove(endpoint);
        }
        self.revision = next_revision;
        Ok(removed)
    }

    /// Expire registrations at the exact expiry instant. Returns the removed
    /// endpoints so the transport owner can reconcile any pending forwarding.
    pub fn purge_expired(
        &mut self,
        now_unix_seconds: u64,
    ) -> Result<Vec<BacnetIpEndpoint>, BacnetBbmdError> {
        if now_unix_seconds == 0 {
            return Err(BacnetBbmdError::InvalidFdt);
        }
        self.validate()?;
        let expired: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.is_expired_at(now_unix_seconds))
            .map(|(endpoint, _)| *endpoint)
            .collect();
        if !expired.is_empty() {
            let next_revision = self
                .revision
                .checked_add(1)
                .ok_or(BacnetBbmdError::RevisionExhausted)?;
            for endpoint in &expired {
                self.entries.remove(endpoint);
            }
            self.revision = next_revision;
        }
        Ok(expired)
    }

    fn bump_revision(&mut self) -> Result<(), BacnetBbmdError> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        Ok(())
    }
}

/// Durable Station snapshot for BBMD tables. BDT engineering changes and
/// FDT lease state share one versioned envelope while retaining independent
/// table revisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetBbmdTableSnapshot {
    pub schema_version: u16,
    pub bdt: BacnetBdt,
    pub fdt: BacnetFdt,
}

impl BacnetBbmdTableSnapshot {
    pub fn validate(&self) -> Result<(), BacnetBbmdError> {
        if self.schema_version != BACNET_BBMD_SCHEMA_VERSION {
            return Err(BacnetBbmdError::InvalidSnapshot);
        }
        self.bdt.validate()?;
        self.fdt.validate()
    }

    pub fn capture(bdt: &BacnetBdt, fdt: &BacnetFdt) -> Result<Self, BacnetBbmdError> {
        let snapshot = Self {
            schema_version: BACNET_BBMD_SCHEMA_VERSION,
            bdt: bdt.clone(),
            fdt: fdt.clone(),
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    /// Apply BDT and FDT engineering edits as one Station transaction.
    /// Both table revisions are checked before either live table is replaced;
    /// validation/revision exhaustion in either candidate leaves both intact.
    pub fn replace_tables(
        bdt: &mut BacnetBdt,
        fdt: &mut BacnetFdt,
        expected_bdt_revision: u64,
        bdt_entries: Vec<BacnetBdtEntry>,
        expected_fdt_revision: u64,
        fdt_entries: Vec<BacnetFdtEntry>,
    ) -> Result<(), BacnetBbmdError> {
        if bdt.revision != expected_bdt_revision || fdt.revision != expected_fdt_revision {
            return Err(BacnetBbmdError::RevisionConflict);
        }
        let mut next_bdt = bdt.clone();
        let mut next_fdt = fdt.clone();
        next_bdt.replace_entries(expected_bdt_revision, bdt_entries)?;
        next_fdt.replace_entries(expected_fdt_revision, fdt_entries)?;
        next_bdt.validate()?;
        next_fdt.validate()?;
        *bdt = next_bdt;
        *fdt = next_fdt;
        Ok(())
    }

    pub fn restore(
        &self,
        bdt: &mut BacnetBdt,
        fdt: &mut BacnetFdt,
        now_unix_seconds: u64,
    ) -> Result<Vec<BacnetIpEndpoint>, BacnetBbmdError> {
        if now_unix_seconds == 0 {
            return Err(BacnetBbmdError::InvalidFdt);
        }
        self.validate()?;
        let mut next_bdt = self.bdt.clone();
        let mut next_fdt = self.fdt.clone();
        let expired = next_fdt.purge_expired(now_unix_seconds)?;
        *bdt = next_bdt;
        *fdt = next_fdt;
        Ok(expired)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetBvllForwardKind {
    BdtSubnetBroadcast,
    FdtForeignDeviceUnicast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetBvllForwardTarget {
    pub endpoint: BacnetIpEndpoint,
    pub kind: BacnetBvllForwardKind,
}

/// Station-side BBMD forwarding plan. The Worker encodes Forwarded-NPDU BVLL
/// and transmits each target. Source exclusion prevents reflecting a broadcast
/// to the BBMD/FDT endpoint from which it was received.
pub fn plan_broadcast_forwarding(
    bdt: &BacnetBdt,
    fdt: &BacnetFdt,
    source: Option<BacnetIpEndpoint>,
    now_unix_seconds: u64,
) -> Result<Vec<BacnetBvllForwardTarget>, BacnetBbmdError> {
    bdt.validate()?;
    fdt.validate()?;
    if now_unix_seconds == 0 {
        return Err(BacnetBbmdError::InvalidFdt);
    }
    if let Some(source) = source {
        source.validate()?;
    }
    let mut targets = Vec::with_capacity(bdt.entries.len() + fdt.entries.len());
    for peer in &bdt.entries {
        if Some(peer.endpoint) != source {
            // The BDT mask determines the directed broadcast destination for
            // the peer subnet. Sending to the BBMD unicast address bypasses
            // the subnet distribution behavior.
            targets.push(BacnetBvllForwardTarget {
                endpoint: BacnetIpEndpoint {
                    address: peer.directed_broadcast(),
                    port: peer.endpoint.port,
                },
                kind: BacnetBvllForwardKind::BdtSubnetBroadcast,
            });
        }
    }
    for entry in fdt.entries.values() {
        if !entry.is_expired_at(now_unix_seconds) && Some(entry.endpoint) != source {
            targets.push(BacnetBvllForwardTarget {
                endpoint: entry.endpoint,
                kind: BacnetBvllForwardKind::FdtForeignDeviceUnicast,
            });
        }
    }
    targets.sort_by_key(|target| target.endpoint);
    targets.dedup_by_key(|target| target.endpoint);
    Ok(targets)
}

/// A Forwarded-NPDU received from another BBMD is already on the distribution
/// path. Do not send it to BDT peers again: that can create forwarding loops.
/// Only live Foreign Device registrations receive the unicast copy. Delivery
/// to the local subnet is performed by the receiving BACnet/IP link.
pub fn plan_forwarded_npdu_to_foreign_devices(
    fdt: &BacnetFdt,
    source_bbmd: BacnetIpEndpoint,
    now_unix_seconds: u64,
) -> Result<Vec<BacnetBvllForwardTarget>, BacnetBbmdError> {
    fdt.validate()?;
    source_bbmd.validate()?;
    if now_unix_seconds == 0 {
        return Err(BacnetBbmdError::InvalidFdt);
    }
    let mut targets: Vec<_> = fdt
        .entries
        .values()
        .filter(|entry| !entry.is_expired_at(now_unix_seconds) && entry.endpoint != source_bbmd)
        .map(|entry| BacnetBvllForwardTarget {
            endpoint: entry.endpoint,
            kind: BacnetBvllForwardKind::FdtForeignDeviceUnicast,
        })
        .collect();
    targets.sort_by_key(|target| target.endpoint);
    targets.dedup_by_key(|target| target.endpoint);
    Ok(targets)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetForeignDeviceRegistrationConfig {
    pub enabled: bool,
    pub bbmd: BacnetIpEndpoint,
    pub lifetime_seconds: u32,
}

impl BacnetForeignDeviceRegistrationConfig {
    pub fn validate(&self) -> Result<(), BacnetBbmdError> {
        self.bbmd.validate()?;
        if !(1..=BACNET_FDT_MAX_TTL_SECONDS).contains(&self.lifetime_seconds) {
            return Err(BacnetBbmdError::InvalidRegistration);
        }
        Ok(())
    }

    /// Niagara registration ticket is renewed before TTL expiry. The exact
    /// transport retry policy remains owned by the Station/Worker supervisor.
    pub fn renewal_due_at(
        &self,
        registered_at_unix_seconds: u64,
    ) -> Result<Option<u64>, BacnetBbmdError> {
        self.validate()?;
        if !self.enabled {
            return Ok(None);
        }
        let ttl = u64::from(self.lifetime_seconds);
        registered_at_unix_seconds
            .checked_add(
                ttl.saturating_sub(u64::from(BACNET_FDT_RENEW_OVERLAP_SECONDS))
                    .max(30),
            )
            .map(Some)
            .ok_or(BacnetBbmdError::TimeOverflow)
    }
}

/// BVLL operation delegated to the BACnet/IP C worker. The Station owns
/// scheduling, generation fencing and retry policy; the worker only sends the
/// corresponding Register-Foreign-Device or Delete-Foreign-Device BVLL frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetForeignDeviceOperation {
    Register,
    Unregister,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetForeignDevicePhase {
    Disabled,
    Due,
    InFlight,
    Registered,
    Backoff,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetForeignDeviceAction {
    pub request_id: u64,
    pub generation: u64,
    pub operation: BacnetForeignDeviceOperation,
    pub bbmd: BacnetIpEndpoint,
    /// Present only for Register-Foreign-Device.
    pub lifetime_seconds: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetForeignDeviceRegistrationRuntime {
    pub config: BacnetForeignDeviceRegistrationConfig,
    /// Station deployment generation; late worker responses from older
    /// generations are rejected and cannot resurrect an obsolete registration.
    pub generation: u64,
    pub revision: u64,
    pub phase: BacnetForeignDevicePhase,
    pub registered_at_unix_seconds: Option<u64>,
    pub next_action_at_unix_seconds: Option<u64>,
    pub retry_attempt: u8,
    /// Deadline for the outstanding BVLC-Result; absent outside InFlight.
    #[serde(default)]
    pub pending_deadline_unix_seconds: Option<u64>,
    next_request_id: u64,
    pending: Option<BacnetForeignDeviceAction>,
}

impl BacnetForeignDeviceRegistrationRuntime {
    pub fn new(
        config: BacnetForeignDeviceRegistrationConfig,
        generation: u64,
        now_unix_seconds: u64,
    ) -> Result<Self, BacnetBbmdError> {
        config.validate()?;
        if generation == 0 || now_unix_seconds == 0 {
            return Err(BacnetBbmdError::InvalidRegistration);
        }
        let enabled = config.enabled;
        Ok(Self {
            phase: if enabled {
                BacnetForeignDevicePhase::Due
            } else {
                BacnetForeignDevicePhase::Disabled
            },
            config,
            generation,
            revision: 1,
            registered_at_unix_seconds: None,
            next_action_at_unix_seconds: enabled.then_some(now_unix_seconds),
            retry_attempt: 0,
            pending_deadline_unix_seconds: None,
            next_request_id: 1,
            pending: None,
        })
    }

    /// Validate a deserialized runtime snapshot before Station resumes its
    /// timer. This prevents corrupt/incompatible state from replaying stale
    /// worker requests or silently losing an active foreign-device lease.
    pub fn validate_snapshot(&self) -> Result<(), BacnetBbmdError> {
        self.config.validate()?;
        if self.generation == 0
            || self.revision == 0
            || self.next_request_id == 0
            || self.retry_attempt > 16
        {
            return Err(BacnetBbmdError::InvalidRuntimeSnapshot);
        }

        match (self.phase, self.pending.as_ref()) {
            (BacnetForeignDevicePhase::InFlight, Some(action)) => {
                if action.request_id == 0
                    || action.request_id >= self.next_request_id
                    || action.generation != self.generation
                    || action.bbmd != self.config.bbmd
                    || action.lifetime_seconds
                        != (action.operation == BacnetForeignDeviceOperation::Register)
                            .then_some(self.config.lifetime_seconds)
                    || self.next_action_at_unix_seconds.is_some()
                    || self.pending_deadline_unix_seconds.is_none()
                {
                    return Err(BacnetBbmdError::InvalidRuntimeSnapshot);
                }
            }
            (BacnetForeignDevicePhase::InFlight, None) | (_, Some(_)) => {
                return Err(BacnetBbmdError::InvalidRuntimeSnapshot)
            }
            (BacnetForeignDevicePhase::Registered, None) => {
                if !self.config.enabled
                    || self.registered_at_unix_seconds.is_none()
                    || self.next_action_at_unix_seconds.is_none()
                {
                    return Err(BacnetBbmdError::InvalidRuntimeSnapshot);
                }
            }
            (BacnetForeignDevicePhase::Disabled, None) => {
                if self.config.enabled
                    || self.registered_at_unix_seconds.is_some()
                    || self.next_action_at_unix_seconds.is_some()
                {
                    return Err(BacnetBbmdError::InvalidRuntimeSnapshot);
                }
            }
            (BacnetForeignDevicePhase::Due | BacnetForeignDevicePhase::Backoff, None) => {
                if self.next_action_at_unix_seconds.is_none()
                    || (self.phase == BacnetForeignDevicePhase::Backoff && self.retry_attempt == 0)
                    || (self.phase == BacnetForeignDevicePhase::Due && self.retry_attempt != 0)
                {
                    return Err(BacnetBbmdError::InvalidRuntimeSnapshot);
                }
            }
        }
        if self.phase != BacnetForeignDevicePhase::InFlight
            && self.pending_deadline_unix_seconds.is_some()
        {
            return Err(BacnetBbmdError::InvalidRuntimeSnapshot);
        }
        Ok(())
    }

    /// Change enablement only through a newer Station generation. If an
    /// earlier registration exists, disabling schedules an explicit BVLL
    /// Delete-Foreign-Device instead of silently forgetting the remote lease.
    pub fn set_enabled(
        &mut self,
        enabled: bool,
        generation: u64,
        now_unix_seconds: u64,
    ) -> Result<(), BacnetBbmdError> {
        let mut candidate = self.clone();
        candidate.set_enabled_inner(enabled, generation, now_unix_seconds)?;
        *self = candidate;
        Ok(())
    }

    fn set_enabled_inner(
        &mut self,
        enabled: bool,
        generation: u64,
        now_unix_seconds: u64,
    ) -> Result<(), BacnetBbmdError> {
        if generation <= self.generation || now_unix_seconds == 0 {
            return Err(BacnetBbmdError::StaleGeneration);
        }
        let registration_may_have_reached_bbmd = self
            .pending
            .as_ref()
            .is_some_and(|action| action.operation == BacnetForeignDeviceOperation::Register);
        self.config.enabled = enabled;
        self.generation = generation;
        self.pending = None;
        self.pending_deadline_unix_seconds = None;
        if registration_may_have_reached_bbmd && self.registered_at_unix_seconds.is_none() {
            // A register request may have reached the BBMD before its response
            // was fenced by this deployment change. Conservatively issue an
            // unregister when disabling rather than leaking a remote FDT lease.
            self.registered_at_unix_seconds = Some(now_unix_seconds);
        }
        self.retry_attempt = 0;
        let cleanup_required = self.registered_at_unix_seconds.is_some();
        self.next_action_at_unix_seconds =
            (enabled || cleanup_required).then_some(now_unix_seconds);
        self.phase = if enabled || cleanup_required {
            BacnetForeignDevicePhase::Due
        } else {
            BacnetForeignDevicePhase::Disabled
        };
        self.bump_revision()
    }

    /// Produce at most one outstanding BVLL action. Callers send the returned
    /// action through the worker and feed its correlated response to complete.
    pub fn begin_due_action(
        &mut self,
        now_unix_seconds: u64,
    ) -> Result<Option<BacnetForeignDeviceAction>, BacnetBbmdError> {
        let mut candidate = self.clone();
        let action = candidate.begin_due_action_inner(now_unix_seconds)?;
        *self = candidate;
        Ok(action)
    }

    fn begin_due_action_inner(
        &mut self,
        now_unix_seconds: u64,
    ) -> Result<Option<BacnetForeignDeviceAction>, BacnetBbmdError> {
        if self.pending.is_some() {
            return Ok(None);
        }
        let due_at = self.next_action_at_unix_seconds.unwrap_or(u64::MAX);
        if now_unix_seconds < due_at {
            return Ok(None);
        }

        let operation = if !self.config.enabled {
            if self.registered_at_unix_seconds.is_some() {
                BacnetForeignDeviceOperation::Unregister
            } else {
                self.phase = BacnetForeignDevicePhase::Disabled;
                self.next_action_at_unix_seconds = None;
                return Ok(None);
            }
        } else {
            BacnetForeignDeviceOperation::Register
        };
        let request_id = self.next_request_id;
        self.next_request_id = self
            .next_request_id
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        let action = BacnetForeignDeviceAction {
            request_id,
            generation: self.generation,
            operation,
            bbmd: self.config.bbmd,
            lifetime_seconds: (operation == BacnetForeignDeviceOperation::Register)
                .then_some(self.config.lifetime_seconds),
        };
        self.pending = Some(action.clone());
        self.pending_deadline_unix_seconds = Some(
            now_unix_seconds
                .checked_add(BACNET_BVLL_RESULT_TIMEOUT_SECONDS)
                .ok_or(BacnetBbmdError::TimeOverflow)?,
        );
        self.phase = BacnetForeignDevicePhase::InFlight;
        self.next_action_at_unix_seconds = None;
        self.bump_revision()?;
        Ok(Some(action))
    }

    /// Expire an unanswered BVLC request. A lost BVLC-Result must not leave
    /// the registration permanently InFlight; timeout follows the same
    /// bounded exponential retry schedule as an explicit BBMD rejection.
    pub fn expire_pending_result(
        &mut self,
        now_unix_seconds: u64,
    ) -> Result<bool, BacnetBbmdError> {
        let mut candidate = self.clone();
        let expired = candidate.expire_pending_result_inner(now_unix_seconds)?;
        *self = candidate;
        Ok(expired)
    }

    fn expire_pending_result_inner(
        &mut self,
        now_unix_seconds: u64,
    ) -> Result<bool, BacnetBbmdError> {
        let Some(deadline) = self.pending_deadline_unix_seconds else {
            return Ok(false);
        };
        if now_unix_seconds < deadline {
            return Ok(false);
        }
        if self.phase != BacnetForeignDevicePhase::InFlight || self.pending.is_none() {
            return Err(BacnetBbmdError::InvalidRuntimeSnapshot);
        }
        self.pending = None;
        self.pending_deadline_unix_seconds = None;
        self.retry_attempt = self.retry_attempt.saturating_add(1).min(16);
        let delay = 1u64
            .checked_shl(u32::from(self.retry_attempt.saturating_sub(1)))
            .unwrap_or(60)
            .min(60);
        self.next_action_at_unix_seconds = Some(
            now_unix_seconds
                .checked_add(delay)
                .ok_or(BacnetBbmdError::TimeOverflow)?,
        );
        self.phase = BacnetForeignDevicePhase::Backoff;
        self.bump_revision()?;
        Ok(true)
    }

    /// Complete a registration only after the BACnet/IP worker has decoded
    /// a BVLC-Result from the configured BBMD. A successful local UDP send is
    /// deliberately not sufficient evidence that the remote BBMD accepted us.
    /// BVLC result code zero means success; every nonzero result is a rejection.
    pub fn complete_bvll_result(
        &mut self,
        request_id: u64,
        generation: u64,
        source: BacnetIpEndpoint,
        result_code: u16,
        now_unix_seconds: u64,
    ) -> Result<(), BacnetBbmdError> {
        if source != self.config.bbmd {
            return Err(BacnetBbmdError::UnexpectedBbmdResponse);
        }
        let pending = self
            .pending
            .as_ref()
            .ok_or(BacnetBbmdError::NoPendingAction)?;
        if pending.operation != BacnetForeignDeviceOperation::Register {
            return Err(BacnetBbmdError::UnexpectedBbmdResponse);
        }
        self.complete(request_id, generation, result_code == 0, now_unix_seconds)
    }

    /// Correlate a decoded BVLC result with both request id and Station
    /// generation. Call this only after the worker has matched the response
    /// to its outstanding BBMD request; do not pass local UDP-send success.
    /// Failed registrations back off exponentially (capped at 60 seconds);
    /// successful registrations schedule renewal before the configured TTL.
    pub fn complete(
        &mut self,
        request_id: u64,
        generation: u64,
        succeeded: bool,
        now_unix_seconds: u64,
    ) -> Result<(), BacnetBbmdError> {
        let mut candidate = self.clone();
        candidate.complete_inner(request_id, generation, succeeded, now_unix_seconds)?;
        *self = candidate;
        Ok(())
    }

    fn complete_inner(
        &mut self,
        request_id: u64,
        generation: u64,
        succeeded: bool,
        now_unix_seconds: u64,
    ) -> Result<(), BacnetBbmdError> {
        if now_unix_seconds == 0 || generation != self.generation {
            return Err(BacnetBbmdError::StaleGeneration);
        }
        let pending = self
            .pending
            .as_ref()
            .ok_or(BacnetBbmdError::NoPendingAction)?;
        if pending.request_id != request_id || pending.generation != generation {
            return Err(BacnetBbmdError::StaleResponse);
        }
        let operation = pending.operation;
        self.pending = None;
        self.pending_deadline_unix_seconds = None;
        if !succeeded {
            self.retry_attempt = self.retry_attempt.saturating_add(1).min(16);
            let delay = 1u64
                .checked_shl(u32::from(self.retry_attempt.saturating_sub(1)))
                .unwrap_or(60)
                .min(60);
            self.next_action_at_unix_seconds = Some(
                now_unix_seconds
                    .checked_add(delay)
                    .ok_or(BacnetBbmdError::TimeOverflow)?,
            );
            self.phase = BacnetForeignDevicePhase::Backoff;
            return self.bump_revision();
        }

        self.retry_attempt = 0;
        match operation {
            BacnetForeignDeviceOperation::Register => {
                self.registered_at_unix_seconds = Some(now_unix_seconds);
                self.next_action_at_unix_seconds = self.config.renewal_due_at(now_unix_seconds)?;
                self.phase = BacnetForeignDevicePhase::Registered;
            }
            BacnetForeignDeviceOperation::Unregister => {
                self.registered_at_unix_seconds = None;
                self.next_action_at_unix_seconds = None;
                self.phase = BacnetForeignDevicePhase::Disabled;
            }
        }
        self.bump_revision()
    }

    fn bump_revision(&mut self) -> Result<(), BacnetBbmdError> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetBbmdError::RevisionExhausted)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetBbmdError {
    InvalidEndpoint,
    InvalidBroadcastMask,
    InvalidBdtAddress,
    InvalidBdt,
    InvalidFdt,
    InvalidFdtEntry,
    InvalidRegistration,
    DuplicateBdtPeer,
    DuplicateFdtEndpoint,
    FdtKeyMismatch,
    BdtCapacity,
    FdtCapacity,
    RevisionExhausted,
    TimeOverflow,
    StaleGeneration,
    StaleResponse,
    NoPendingAction,
    InvalidRuntimeSnapshot,
    InvalidSnapshot,
    RevisionConflict,
    UnexpectedBbmdResponse,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(last: u8) -> BacnetIpEndpoint {
        BacnetIpEndpoint {
            address: Ipv4Addr::new(192, 0, 2, last),
            port: 47808,
        }
    }

    #[test]
    fn bdt_validates_masks_and_computes_directed_broadcast() {
        let entry = BacnetBdtEntry {
            endpoint: endpoint(10),
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        };
        assert_eq!(
            entry.validate().unwrap().directed_broadcast(),
            Ipv4Addr::new(192, 0, 2, 255)
        );
        assert_eq!(
            BacnetBdtEntry {
                broadcast_mask: Ipv4Addr::new(255, 0, 255, 0),
                ..entry
            }
            .validate(),
            Err(BacnetBbmdError::InvalidBroadcastMask)
        );
        assert_eq!(
            BacnetBdtEntry {
                broadcast_mask: Ipv4Addr::UNSPECIFIED,
                ..entry
            }
            .validate(),
            Err(BacnetBbmdError::InvalidBroadcastMask)
        );
    }

    #[test]
    fn fdt_registration_refreshes_and_expires_at_deadline() {
        let mut fdt = BacnetFdt::default();
        let ep = endpoint(20);
        fdt.register(ep, 120, 1_000).unwrap();
        fdt.register(ep, 240, 1_100).unwrap();
        assert_eq!(fdt.entries.len(), 1);
        assert_eq!(fdt.entries[&ep].expires_at_unix_seconds, 1_370);
        assert!(fdt.purge_expired(1_369).unwrap().is_empty());
        assert_eq!(fdt.purge_expired(1_370).unwrap(), vec![ep]);
    }

    #[test]
    fn fdt_replace_is_atomic_and_uses_optimistic_revision() {
        let mut fdt = BacnetFdt::default();
        let first = endpoint(20);
        let second = endpoint(21);
        fdt.register(first, 120, 1_000).unwrap();
        let before = fdt.clone();
        let replacement = BacnetFdtEntry {
            endpoint: second,
            time_to_live_seconds: 240,
            expires_at_unix_seconds: 1_500,
        };
        assert_eq!(
            fdt.replace_entries(1, vec![replacement.clone()]),
            Err(BacnetBbmdError::RevisionConflict)
        );
        assert_eq!(fdt, before);
        assert_eq!(
            fdt.replace_entries(2, vec![replacement.clone(), replacement]),
            Err(BacnetBbmdError::DuplicateFdtEndpoint)
        );
        assert_eq!(fdt, before);
        fdt.replace_entries(
            2,
            vec![BacnetFdtEntry {
                endpoint: second,
                time_to_live_seconds: 240,
                expires_at_unix_seconds: 1_500,
            }],
        )
        .unwrap();
        assert_eq!(fdt.revision, 3);
        assert_eq!(fdt.entries.len(), 1);
        assert!(fdt.entries.contains_key(&second));
        assert!(fdt.validate().is_ok());
    }

    #[test]
    fn bdt_upsert_many_is_atomic_and_bumps_revision_once() {
        let mut bdt = BacnetBdt::default();
        let first = BacnetBdtEntry {
            endpoint: endpoint(10),
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        };
        let second = BacnetBdtEntry {
            endpoint: endpoint(11),
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        };
        let invalid = BacnetBdtEntry {
            endpoint: endpoint(12),
            broadcast_mask: Ipv4Addr::new(255, 0, 255, 0),
        };
        assert_eq!(
            bdt.upsert_many(1, &[first, invalid]),
            Err(BacnetBbmdError::InvalidBroadcastMask)
        );
        assert_eq!(bdt, BacnetBdt::default());
        assert_eq!(
            bdt.upsert_many(1, &[first, first]),
            Err(BacnetBbmdError::DuplicateBdtPeer)
        );
        assert_eq!(bdt, BacnetBdt::default());
        assert_eq!(
            bdt.upsert_many(1, &[first, second]).unwrap(),
            vec![endpoint(10), endpoint(11)]
        );
        assert_eq!(bdt.revision, 2);
        assert_eq!(bdt.entries.len(), 2);
        assert!(bdt.validate().is_ok());
    }

    #[test]
    fn fdt_register_many_is_atomic_and_bumps_revision_once() {
        let mut fdt = BacnetFdt::default();
        let first = endpoint(20);
        let second = endpoint(21);
        assert_eq!(
            fdt.register_many(1, &[(first, 120), (first, 240)], 1_000),
            Err(BacnetBbmdError::DuplicateFdtEndpoint)
        );
        assert_eq!(fdt, BacnetFdt::default());
        assert_eq!(
            fdt.register_many(1, &[(first, 120), (second, 0)], 1_000),
            Err(BacnetBbmdError::InvalidRegistration)
        );
        assert_eq!(fdt, BacnetFdt::default());
        assert_eq!(
            fdt.register_many(1, &[(first, 120), (second, 240)], 1_000)
                .unwrap(),
            vec![first, second]
        );
        assert_eq!(fdt.revision, 2);
        assert_eq!(fdt.entries.len(), 2);
        assert_eq!(fdt.entries[&first].expires_at_unix_seconds, 1_150);
        assert_eq!(fdt.entries[&second].expires_at_unix_seconds, 1_270);
        assert!(fdt.validate().is_ok());
    }

    #[test]
    fn fdt_unregister_many_is_revision_fenced_atomic_and_single_bump() {
        let mut fdt = BacnetFdt::default();
        let first = endpoint(20);
        let second = endpoint(21);
        fdt.register(first, 120, 1_000).unwrap();
        fdt.register(second, 120, 1_000).unwrap();
        let before = fdt.clone();

        assert_eq!(
            fdt.unregister_many(1, &[first]),
            Err(BacnetBbmdError::RevisionConflict)
        );
        assert_eq!(fdt, before);
        assert_eq!(
            fdt.unregister_many(3, &[first, first]),
            Err(BacnetBbmdError::DuplicateFdtEndpoint)
        );
        assert_eq!(fdt, before);
        assert_eq!(
            fdt.unregister_many(3, &[first, endpoint(99)]).unwrap(),
            vec![first]
        );
        assert_eq!(fdt.revision, 4);
        assert_eq!(fdt.entries.len(), 1);
        assert!(fdt.entries.contains_key(&second));
        assert_eq!(fdt.unregister_many(4, &[endpoint(98)]).unwrap(), Vec::new());
        assert_eq!(fdt.revision, 4);
        assert!(fdt.validate().is_ok());
    }

    #[test]
    fn bbmd_table_edit_is_atomic_across_bdt_and_fdt() {
        let mut bdt = BacnetBdt::default();
        let mut fdt = BacnetFdt::default();
        let peer = BacnetBdtEntry {
            endpoint: endpoint(10),
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        };
        let foreign = BacnetFdtEntry {
            endpoint: endpoint(20),
            time_to_live_seconds: 120,
            expires_at_unix_seconds: 2_000,
        };
        let before_bdt = bdt.clone();
        let before_fdt = fdt.clone();

        assert_eq!(
            BacnetBbmdTableSnapshot::replace_tables(
                &mut bdt,
                &mut fdt,
                1,
                vec![peer],
                99,
                vec![foreign.clone()]
            ),
            Err(BacnetBbmdError::RevisionConflict)
        );
        assert_eq!(bdt, before_bdt);
        assert_eq!(fdt, before_fdt);

        assert_eq!(
            BacnetBbmdTableSnapshot::replace_tables(
                &mut bdt,
                &mut fdt,
                1,
                vec![peer],
                1,
                vec![BacnetFdtEntry {
                    time_to_live_seconds: 0,
                    ..foreign.clone()
                }]
            ),
            Err(BacnetBbmdError::InvalidFdtEntry)
        );
        assert_eq!(bdt, before_bdt);
        assert_eq!(fdt, before_fdt);

        BacnetBbmdTableSnapshot::replace_tables(
            &mut bdt,
            &mut fdt,
            1,
            vec![peer],
            1,
            vec![foreign],
        )
        .unwrap();
        assert_eq!(bdt.revision, 2);
        assert_eq!(fdt.revision, 2);
        assert_eq!(bdt.entries, vec![peer]);
        assert_eq!(fdt.entries.len(), 1);
    }

    #[test]
    fn forwarding_excludes_source_and_expired_foreign_devices() {
        let mut bdt = BacnetBdt::default();
        bdt.upsert(BacnetBdtEntry {
            endpoint: endpoint(10),
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        })
        .unwrap();
        let mut fdt = BacnetFdt::default();
        fdt.register(endpoint(20), 30, 100).unwrap();
        let targets = plan_broadcast_forwarding(&bdt, &fdt, Some(endpoint(10)), 130).unwrap();
        assert!(targets.is_empty());
    }

    #[test]
    fn local_broadcast_uses_bdt_directed_broadcast_address() {
        let mut bdt = BacnetBdt::default();
        bdt.upsert(BacnetBdtEntry {
            endpoint: endpoint(10),
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        })
        .unwrap();
        let fdt = BacnetFdt::default();
        let targets = plan_broadcast_forwarding(&bdt, &fdt, None, 100).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(
            targets[0].endpoint,
            BacnetIpEndpoint {
                address: Ipv4Addr::new(192, 0, 2, 255),
                port: 47808,
            }
        );
        assert_eq!(targets[0].kind, BacnetBvllForwardKind::BdtSubnetBroadcast);
    }

    #[test]
    fn forwarded_npdu_is_not_rebroadcast_to_bdt_peers() {
        let mut bdt = BacnetBdt::default();
        bdt.upsert(BacnetBdtEntry {
            endpoint: endpoint(10),
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        })
        .unwrap();
        let mut fdt = BacnetFdt::default();
        fdt.register(endpoint(20), 120, 100).unwrap();
        fdt.register(endpoint(21), 120, 100).unwrap();

        let targets = plan_forwarded_npdu_to_foreign_devices(&fdt, endpoint(10), 110).unwrap();
        assert_eq!(targets.len(), 2);
        assert!(targets.iter().all(|target| {
            target.kind == BacnetBvllForwardKind::FdtForeignDeviceUnicast
                && target.endpoint != endpoint(10)
        }));
        assert_eq!(
            plan_forwarded_npdu_to_foreign_devices(&fdt, endpoint(10), 250).unwrap(),
            Vec::new()
        );
    }

    #[test]
    fn bdt_remove_many_is_revision_fenced_atomic_and_single_bump() {
        let mut bdt = BacnetBdt::default();
        let first = endpoint(10);
        let second = endpoint(11);
        let entry = |endpoint| BacnetBdtEntry {
            endpoint,
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        };
        bdt.upsert(entry(first)).unwrap();
        bdt.upsert(entry(second)).unwrap();
        let before = bdt.clone();

        assert_eq!(
            bdt.remove_many(1, &[first]),
            Err(BacnetBbmdError::RevisionConflict)
        );
        assert_eq!(bdt, before);
        assert_eq!(
            bdt.remove_many(3, &[first, first]),
            Err(BacnetBbmdError::DuplicateBdtPeer)
        );
        assert_eq!(bdt, before);
        assert_eq!(
            bdt.remove_many(3, &[first, endpoint(99)]).unwrap(),
            vec![first]
        );
        assert_eq!(bdt.revision, 4);
        assert_eq!(bdt.entries.len(), 1);
        assert_eq!(bdt.entries[0].endpoint, second);
        assert_eq!(bdt.remove_many(4, &[endpoint(98)]).unwrap(), Vec::new());
        assert_eq!(bdt.revision, 4);
        assert!(bdt.validate().is_ok());
    }

    #[test]
    fn bdt_replace_is_atomic_and_uses_optimistic_revision() {
        let mut bdt = BacnetBdt::default();
        let first = BacnetBdtEntry {
            endpoint: endpoint(10),
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        };
        bdt.replace_entries(1, vec![first]).unwrap();
        assert_eq!(bdt.revision, 2);
        let invalid = BacnetBdtEntry {
            endpoint: endpoint(11),
            broadcast_mask: Ipv4Addr::new(255, 0, 255, 0),
        };
        assert_eq!(
            bdt.replace_entries(2, vec![invalid]),
            Err(BacnetBbmdError::InvalidBroadcastMask)
        );
        assert_eq!(bdt.entries, vec![first]);
        assert_eq!(
            bdt.replace_entries(1, Vec::new()),
            Err(BacnetBbmdError::RevisionConflict)
        );
    }

    #[test]
    fn bbmd_snapshot_restore_prunes_expired_fdt_without_partial_state() {
        let mut bdt = BacnetBdt::default();
        bdt.upsert(BacnetBdtEntry {
            endpoint: endpoint(10),
            broadcast_mask: Ipv4Addr::new(255, 255, 255, 0),
        })
        .unwrap();
        let mut fdt = BacnetFdt::default();
        fdt.register(endpoint(20), 30, 100).unwrap();
        fdt.register(endpoint(21), 60, 100).unwrap();
        let snapshot = BacnetBbmdTableSnapshot::capture(&bdt, &fdt).unwrap();

        let mut restored_bdt = BacnetBdt::default();
        let mut restored_fdt = BacnetFdt::default();
        let expired = snapshot
            .restore(&mut restored_bdt, &mut restored_fdt, 160)
            .unwrap();
        assert_eq!(expired, vec![endpoint(20)]);
        assert_eq!(restored_bdt.entries, bdt.entries);
        assert!(restored_fdt.entries.contains_key(&endpoint(21)));
        assert!(!restored_fdt.entries.contains_key(&endpoint(20)));
    }

    #[test]
    fn fdt_purge_rejects_zero_clock_and_invalid_snapshot_without_mutation() {
        let mut fdt = BacnetFdt::default();
        fdt.register(endpoint(20), 30, 100).unwrap();
        let before = fdt.clone();
        assert_eq!(fdt.purge_expired(0), Err(BacnetBbmdError::InvalidFdt));
        assert_eq!(fdt, before);

        fdt.entries.get_mut(&endpoint(20)).unwrap().endpoint = endpoint(21);
        let invalid = fdt.clone();
        assert_eq!(fdt.purge_expired(200), Err(BacnetBbmdError::FdtKeyMismatch));
        assert_eq!(fdt, invalid);
    }

    #[test]
    fn bbmd_table_snapshot_restore_rejects_zero_clock_without_mutation() {
        let mut bdt = BacnetBdt::default();
        let original_bdt = bdt.clone();
        let mut fdt = BacnetFdt::default();
        let original_fdt = fdt.clone();
        let snapshot = BacnetBbmdTableSnapshot::capture(&bdt, &fdt).unwrap();
        assert_eq!(
            snapshot.restore(&mut bdt, &mut fdt, 0),
            Err(BacnetBbmdError::InvalidFdt)
        );
        assert_eq!(bdt, original_bdt);
        assert_eq!(fdt, original_fdt);
    }

    #[test]
    fn foreign_device_requires_matching_bbmd_bvll_success_before_registered() {
        let config = BacnetForeignDeviceRegistrationConfig {
            enabled: true,
            bbmd: endpoint(1),
            lifetime_seconds: 300,
        };
        let mut runtime = BacnetForeignDeviceRegistrationRuntime::new(config, 7, 1_000).unwrap();
        let action = runtime.begin_due_action(1_000).unwrap().unwrap();

        assert_eq!(
            runtime.complete_bvll_result(action.request_id, 7, endpoint(2), 0, 1_001),
            Err(BacnetBbmdError::UnexpectedBbmdResponse)
        );
        assert_eq!(runtime.phase, BacnetForeignDevicePhase::InFlight);

        runtime
            .complete_bvll_result(action.request_id, 7, endpoint(1), 0, 1_002)
            .unwrap();
        assert_eq!(runtime.phase, BacnetForeignDevicePhase::Registered);
        assert_eq!(runtime.registered_at_unix_seconds, Some(1_002));
    }

    #[test]
    fn foreign_device_missing_bvll_result_times_out_and_retries() {
        let config = BacnetForeignDeviceRegistrationConfig {
            enabled: true,
            bbmd: endpoint(1),
            lifetime_seconds: 300,
        };
        let mut runtime = BacnetForeignDeviceRegistrationRuntime::new(config, 7, 1_000).unwrap();
        let action = runtime.begin_due_action(1_000).unwrap().unwrap();
        assert_eq!(
            runtime.pending_deadline_unix_seconds,
            Some(1_000 + BACNET_BVLL_RESULT_TIMEOUT_SECONDS)
        );
        assert!(!runtime.expire_pending_result(1_004).unwrap());
        assert_eq!(runtime.phase, BacnetForeignDevicePhase::InFlight);
        assert!(runtime.expire_pending_result(1_005).unwrap());
        assert_eq!(runtime.phase, BacnetForeignDevicePhase::Backoff);
        assert_eq!(runtime.pending_deadline_unix_seconds, None);
        assert_eq!(runtime.next_action_at_unix_seconds, Some(1_006));
        assert_eq!(runtime.retry_attempt, 1);
        assert_eq!(
            runtime.complete_bvll_result(action.request_id, 7, endpoint(1), 0, 1_006),
            Err(BacnetBbmdError::NoPendingAction)
        );
        assert!(runtime.validate_snapshot().is_ok());
    }

    #[test]
    fn foreign_device_bvll_rejection_enters_backoff_not_registered() {
        let config = BacnetForeignDeviceRegistrationConfig {
            enabled: true,
            bbmd: endpoint(1),
            lifetime_seconds: 300,
        };
        let mut runtime = BacnetForeignDeviceRegistrationRuntime::new(config, 7, 1_000).unwrap();
        let action = runtime.begin_due_action(1_000).unwrap().unwrap();
        runtime
            .complete_bvll_result(action.request_id, 7, endpoint(1), 0x0030, 1_001)
            .unwrap();
        assert_eq!(runtime.phase, BacnetForeignDevicePhase::Backoff);
        assert_eq!(runtime.registered_at_unix_seconds, None);
        assert_eq!(runtime.next_action_at_unix_seconds, Some(1_002));
    }

    #[test]
    fn foreign_device_renewal_precedes_expiry() {
        let cfg = BacnetForeignDeviceRegistrationConfig {
            enabled: true,
            bbmd: endpoint(1),
            lifetime_seconds: 300,
        };
        assert_eq!(cfg.renewal_due_at(1_000).unwrap(), Some(1_270));
        let disabled = BacnetForeignDeviceRegistrationConfig {
            enabled: false,
            ..cfg
        };
        assert_eq!(disabled.renewal_due_at(1_000).unwrap(), None);
    }
}

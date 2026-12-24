#![allow(clippy::too_many_arguments)]

//! Station-owned command lease and point-owner journal. Restart advances fencing and drops active grants.
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
const MAGIC: &str = "AVIC-COMMAND-AUTHORITY";
const VERSION: u32 = 1;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECORD: usize = 16384;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandLease {
    pub lease_id: String,
    pub principal_id: String,
    pub station_id: String,
    pub point_scope: BTreeSet<String>,
    pub operations: BTreeSet<String>,
    pub allowed_bacnet_priorities: BTreeSet<u8>,
    pub expires_at_ns: u64,
    pub generation: u64,
    pub fencing_epoch: u64,
}
fn default_owner_operation() -> String {
    "write".to_owned()
}
/// Server-side command arbitration class; distinct from a BACnet Priority_Array slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandPriority {
    Schedule = 10,
    Fbd = 20,
    Operator = 30,
    Safety = 40,
}
fn default_command_priority() -> CommandPriority {
    CommandPriority::Operator
}
fn is_operator_priority(priority: &CommandPriority) -> bool {
    *priority == CommandPriority::Operator
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointCommandOwner {
    pub point_id: String,
    pub command_id: String,
    pub lease_id: String,
    pub principal_id: String,
    /// BACnet Priority_Array slot (1..=16), not the command arbitration class.
    pub priority: u8,
    /// Server-assigned source class used by LEASE → ARB → VALID.
    #[serde(
        default = "default_command_priority",
        skip_serializing_if = "is_operator_priority"
    )]
    pub command_priority: CommandPriority,
    pub generation: u64,
    pub fencing_epoch: u64,
    #[serde(default = "default_owner_operation")]
    pub operation: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorityError {
    InvalidConfiguration,
    Io(io::ErrorKind),
    LockUnavailable,
    CorruptJournal,
    UnsupportedVersion,
    StationMismatch,
    JournalFull,
    InvalidLease,
    InvalidOwner,
    LeaseUnavailable,
    OwnerConflict,
    Fenced,
    AuditRejected,
    Poisoned,
}
impl std::fmt::Display for AuthorityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "command authority WAL error: {self:?}")
    }
}
impl std::error::Error for AuthorityError {}
fn ioerr(e: io::Error) -> AuthorityError {
    AuthorityError::Io(e.kind())
}
fn digest<T: Serialize>(v: &T) -> Result<String, AuthorityError> {
    let b = serde_json::to_vec(v).map_err(|_| AuthorityError::CorruptJournal)?;
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(b) {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    kind: String,
    magic: String,
    version: u32,
    station_id: String,
    checksum: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Fence {
        generation: u64,
        epoch: u64,
    },
    Grant {
        lease: CommandLease,
    },
    Renew {
        lease: CommandLease,
    },
    Revoke {
        id: String,
    },
    Acquire {
        owner: PointCommandOwner,
    },
    Transfer {
        previous: PointCommandOwner,
        owner: PointCommandOwner,
    },
    Release {
        point: String,
        command: String,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    seq: u64,
    prev: String,
    event: Event,
    checksum: String,
}
pub struct CommandAuthorityStore {
    path: PathBuf,
    station: String,
    file: File,
    seq: u64,
    prev: String,
    generation: u64,
    epoch: u64,
    leases: BTreeMap<String, CommandLease>,
    owners: BTreeMap<String, PointCommandOwner>,
    poisoned: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandAuthoritySnapshot {
    pub generation: u64,
    pub fencing_epoch: u64,
    pub lease: Option<CommandLease>,
    pub owner: Option<PointCommandOwner>,
}
/// Readback proof required before retiring a durable BACnet point owner.
/// Fields are private so external callers cannot manufacture reconciliation evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetOwnerReadbackProof {
    point_id: String,
    owner_command_id: String,
    readback_command_id: String,
    worker_id: String,
    generation: u64,
    fencing_epoch: u64,
    priority_slot: u8,
    slot_is_null: bool,
    readback_sequence: u64,
    observed_at_ns: u64,
}
/// Proof that Host aborted a command before any Worker dispatch was attempted.
/// The constructor is crate-private and is called only on the pre-dispatch rollback path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreDispatchOwnerReleaseProof {
    point_id: String,
    command_id: String,
    worker_id: String,
    generation: u64,
    fencing_epoch: u64,
    reservation_sequence: u64,
}
impl PreDispatchOwnerReleaseProof {
    pub(crate) fn from_host_pre_dispatch_abort(
        point_id: String,
        command_id: String,
        worker_id: String,
        generation: u64,
        fencing_epoch: u64,
        reservation_sequence: u64,
    ) -> Result<Self, AuthorityError> {
        if !CommandAuthorityStore::valid(&point_id)
            || !CommandAuthorityStore::valid(&command_id)
            || !CommandAuthorityStore::valid(&worker_id)
            || generation == 0
            || fencing_epoch == 0
            || reservation_sequence == 0
        {
            return Err(AuthorityError::InvalidOwner);
        }
        Ok(Self {
            point_id,
            command_id,
            worker_id,
            generation,
            fencing_epoch,
            reservation_sequence,
        })
    }
}

impl BacnetOwnerReadbackProof {
    /// Construct only inside the trusted Station/Worker verification path after
    /// validating the authenticated Worker response and independent ReadProperty.
    pub(crate) fn from_verified_worker_readback(
        point_id: String,
        owner_command_id: String,
        readback_command_id: String,
        worker_id: String,
        generation: u64,
        fencing_epoch: u64,
        priority_slot: u8,
        slot_is_null: bool,
        readback_sequence: u64,
        observed_at_ns: u64,
    ) -> Result<Self, AuthorityError> {
        if !CommandAuthorityStore::valid(&point_id)
            || !CommandAuthorityStore::valid(&owner_command_id)
            || !CommandAuthorityStore::valid(&readback_command_id)
            || !CommandAuthorityStore::valid(&worker_id)
            || readback_command_id == owner_command_id
            || generation == 0
            || fencing_epoch == 0
            || !(1..=16).contains(&priority_slot)
            || !slot_is_null
            || readback_sequence == 0
            || observed_at_ns == 0
        {
            return Err(AuthorityError::InvalidOwner);
        }
        Ok(Self {
            point_id,
            owner_command_id,
            readback_command_id,
            worker_id,
            generation,
            fencing_epoch,
            priority_slot,
            slot_is_null,
            readback_sequence,
            observed_at_ns,
        })
    }
}

impl CommandAuthorityStore {
    pub fn open(
        path: impl AsRef<Path>,
        station: impl Into<String>,
        generation: u64,
    ) -> Result<Self, AuthorityError> {
        let path = path.as_ref().to_path_buf();
        let station = station.into();
        if !path.is_absolute() || station.is_empty() || station.len() > 128 || generation == 0 {
            return Err(AuthorityError::InvalidConfiguration);
        }
        if let Some(p) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(p).map_err(ioerr)?
        }
        let mut op = OpenOptions::new();
        op.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            op.mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            op.custom_flags(0x0020_0000);
        }
        let file = op.open(&path).map_err(ioerr)?;
        if !file.metadata().map_err(ioerr)?.is_file() {
            return Err(AuthorityError::InvalidConfiguration);
        }
        FileExt::try_lock_exclusive(&file).map_err(|_| AuthorityError::LockUnavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(ioerr)?
        }
        let mut s = Self {
            path,
            station: station.clone(),
            file,
            seq: 0,
            prev: String::new(),
            generation,
            epoch: 0,
            leases: BTreeMap::new(),
            owners: BTreeMap::new(),
            poisoned: false,
        };
        let len = s.file.metadata().map_err(ioerr)?.len();
        if len > MAX_BYTES {
            return Err(AuthorityError::JournalFull);
        }
        if len == 0 {
            s.header()?
        } else {
            let mut b = Vec::new();
            s.file.seek(SeekFrom::Start(0)).map_err(ioerr)?;
            s.file.read_to_end(&mut b).map_err(ioerr)?;
            if !b.ends_with(b"\n") {
                return Err(AuthorityError::CorruptJournal);
            }
            let mut it = b.split(|x| *x == b'\n').filter(|x| !x.is_empty());
            let h: Header =
                serde_json::from_slice(it.next().ok_or(AuthorityError::CorruptJournal)?)
                    .map_err(|_| AuthorityError::CorruptJournal)?;
            if h.kind != "header" || h.magic != MAGIC {
                return Err(AuthorityError::CorruptJournal);
            }
            if h.version != VERSION {
                return Err(AuthorityError::UnsupportedVersion);
            }
            if h.station_id != station {
                return Err(AuthorityError::StationMismatch);
            }
            if h.checksum != digest(&("header", MAGIC, VERSION, station.as_str()))? {
                return Err(AuthorityError::CorruptJournal);
            }
            for line in it {
                if line.len() > MAX_RECORD {
                    return Err(AuthorityError::CorruptJournal);
                }
                let r: Record =
                    serde_json::from_slice(line).map_err(|_| AuthorityError::CorruptJournal)?;
                if s.seq.checked_add(1) != Some(r.seq)
                    || r.prev != s.prev
                    || r.checksum != digest(&(r.seq, r.prev.as_str(), &r.event))?
                {
                    return Err(AuthorityError::CorruptJournal);
                }
                s.apply(&r.event)?;
                s.seq = r.seq;
                s.prev = r.checksum;
            }
            s.file.seek(SeekFrom::End(0)).map_err(ioerr)?;
        }
        let next_epoch = s
            .epoch
            .checked_add(1)
            .ok_or(AuthorityError::CorruptJournal)?;
        // Fence is applied by append() before the record is written. Do not
        // pre-advance the in-memory epoch here: doing so makes the Fence event
        // appear stale and rejects every freshly opened Station journal.
        // Replayed owners remain as blockers until independent BACnet readback
        // proves that their physical Priority_Array slots were relinquished.
        s.append(Event::Fence {
            generation,
            epoch: next_epoch,
        })?;
        Ok(s)
    }
    fn header(&mut self) -> Result<(), AuthorityError> {
        let h = Header {
            kind: "header".into(),
            magic: MAGIC.into(),
            version: VERSION,
            station_id: self.station.clone(),
            checksum: digest(&("header", MAGIC, VERSION, self.station.as_str()))?,
        };
        let mut b = serde_json::to_vec(&h).map_err(|_| AuthorityError::CorruptJournal)?;
        b.push(b'\n');
        self.file
            .write_all(&b)
            .and_then(|_| self.file.sync_all())
            .map_err(ioerr)?;
        #[cfg(unix)]
        if let Some(p) = self.path.parent() {
            File::open(p).and_then(|f| f.sync_all()).map_err(ioerr)?;
        }
        Ok(())
    }
    fn apply(&mut self, e: &Event) -> Result<(), AuthorityError> {
        match e {
            Event::Fence { generation, epoch } => {
                if *generation == 0 || *epoch <= self.epoch {
                    return Err(AuthorityError::CorruptJournal);
                }
                // A new Station generation fences commands, but does not prove that
                // remote BACnet Priority_Array slots were relinquished. Keep owners as
                // reconciliation tombstones; stale owners block new acquisition.
                self.generation = *generation;
                self.epoch = *epoch;
                self.leases.clear();
            }
            Event::Grant { lease } => {
                if lease.station_id != self.station
                    || lease.generation != self.generation
                    || lease.fencing_epoch != self.epoch
                    || lease.expires_at_ns == 0
                    || !Self::valid(&lease.lease_id)
                    || !Self::valid(&lease.principal_id)
                    || lease.point_scope.is_empty()
                    || lease.point_scope.iter().any(|p| !Self::valid(p))
                    || lease.operations.is_empty()
                    || lease
                        .operations
                        .iter()
                        .any(|op| !matches!(op.as_str(), "write" | "start" | "stop" | "relinquish"))
                    || lease
                        .allowed_bacnet_priorities
                        .iter()
                        .any(|p| !(1..=16).contains(p))
                    || self.leases.contains_key(&lease.lease_id)
                {
                    return Err(AuthorityError::CorruptJournal);
                }
                self.leases.insert(lease.lease_id.clone(), lease.clone());
            }
            Event::Renew { lease } => {
                let previous = self
                    .leases
                    .get(&lease.lease_id)
                    .ok_or(AuthorityError::CorruptJournal)?;
                if lease.station_id != self.station
                    || lease.generation != self.generation
                    || lease.fencing_epoch != self.epoch
                    || lease.expires_at_ns <= previous.expires_at_ns
                    || lease.principal_id != previous.principal_id
                    || lease.point_scope != previous.point_scope
                    || lease.operations != previous.operations
                    || lease.allowed_bacnet_priorities != previous.allowed_bacnet_priorities
                {
                    return Err(AuthorityError::CorruptJournal);
                }
                self.leases.insert(lease.lease_id.clone(), lease.clone());
            }
            Event::Revoke { id } => {
                // Revoking authority must not erase evidence of a physical BACnet write.
                // The durable owner remains a fail-closed blocker until Priority_Array
                // readback reconciliation explicitly releases it.
                if self.leases.remove(id).is_none() {
                    return Err(AuthorityError::CorruptJournal);
                }
            }
            Event::Acquire { owner } => {
                let lease = self
                    .leases
                    .get(&owner.lease_id)
                    .ok_or(AuthorityError::CorruptJournal)?;
                if owner.generation != self.generation
                    || owner.fencing_epoch != self.epoch
                    || lease.generation != self.generation
                    || lease.fencing_epoch != self.epoch
                    || lease.principal_id != owner.principal_id
                    || !lease.point_scope.contains(&owner.point_id)
                    || !matches!(owner.operation.as_str(), "write" | "relinquish")
                    || !lease.operations.contains(&owner.operation)
                    || !(1..=16).contains(&owner.priority)
                    || (owner.operation == "write"
                        && !lease.allowed_bacnet_priorities.contains(&owner.priority))
                    || !Self::valid(&owner.point_id)
                    || !Self::valid(&owner.command_id)
                    || self.owners.contains_key(&owner.point_id)
                {
                    return Err(AuthorityError::CorruptJournal);
                }
                self.owners.insert(owner.point_id.clone(), owner.clone());
            }
            Event::Transfer { previous, owner } => {
                if previous.point_id != owner.point_id
                    || self.owners.get(&previous.point_id) != Some(previous)
                {
                    return Err(AuthorityError::CorruptJournal);
                }
                let lease = self
                    .leases
                    .get(&owner.lease_id)
                    .ok_or(AuthorityError::CorruptJournal)?;
                if owner.generation != self.generation
                    || owner.fencing_epoch != self.epoch
                    || lease.generation != self.generation
                    || lease.fencing_epoch != self.epoch
                    || lease.principal_id != owner.principal_id
                    || !lease.point_scope.contains(&owner.point_id)
                    || !matches!(owner.operation.as_str(), "write" | "relinquish")
                    || !lease.operations.contains(&owner.operation)
                    || !(1..=16).contains(&owner.priority)
                    || (owner.operation == "write"
                        && !lease.allowed_bacnet_priorities.contains(&owner.priority))
                    || !Self::valid(&owner.point_id)
                    || !Self::valid(&owner.command_id)
                    || owner.command_id == previous.command_id
                {
                    return Err(AuthorityError::CorruptJournal);
                }
                self.owners.insert(owner.point_id.clone(), owner.clone());
            }
            Event::Release { point, command } => match self.owners.get(point) {
                Some(owner) if owner.command_id == *command => {
                    self.owners.remove(point);
                }
                _ => return Err(AuthorityError::CorruptJournal),
            },
        }
        Ok(())
    }
    fn append(&mut self, event: Event) -> Result<(), AuthorityError> {
        if self.poisoned {
            return Err(AuthorityError::Poisoned);
        }
        let seq = self
            .seq
            .checked_add(1)
            .ok_or(AuthorityError::CorruptJournal)?;
        let checksum = digest(&(seq, self.prev.as_str(), &event))?;
        let r = Record {
            seq,
            prev: self.prev.clone(),
            event: event.clone(),
            checksum: checksum.clone(),
        };
        let mut b = serde_json::to_vec(&r).map_err(|_| AuthorityError::CorruptJournal)?;
        if b.len() > MAX_RECORD {
            return Err(AuthorityError::CorruptJournal);
        }
        b.push(b'\n');
        if self.file.metadata().map_err(ioerr)?.len() + b.len() as u64 > MAX_BYTES {
            return Err(AuthorityError::JournalFull);
        }

        // Validate and stage the state transition before making the record durable.
        // An invalid transition must never poison an otherwise valid journal.
        let previous_generation = self.generation;
        let previous_epoch = self.epoch;
        let previous_leases = self.leases.clone();
        let previous_owners = self.owners.clone();
        if let Err(error) = self.apply(&event) {
            self.generation = previous_generation;
            self.epoch = previous_epoch;
            self.leases = previous_leases;
            self.owners = previous_owners;
            return Err(error);
        }
        if let Err(error) = self
            .file
            .seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&b))
            .and_then(|_| self.file.sync_all())
        {
            self.generation = previous_generation;
            self.epoch = previous_epoch;
            self.leases = previous_leases;
            self.owners = previous_owners;
            self.poisoned = true;
            return Err(ioerr(error));
        }
        self.seq = seq;
        self.prev = checksum;
        Ok(())
    }
    fn valid(s: &str) -> bool {
        !s.trim().is_empty() && s.len() <= 256 && !s.bytes().any(|b| b.is_ascii_control())
    }
    pub fn grant<F>(&mut self, l: CommandLease, now: u64, audit: F) -> Result<(), AuthorityError>
    where
        F: FnOnce(&CommandLease) -> Result<(), ()>,
    {
        if l.station_id != self.station
            || l.generation != self.generation
            || l.fencing_epoch != self.epoch
            || l.expires_at_ns <= now
            || !Self::valid(&l.lease_id)
            || !Self::valid(&l.principal_id)
            || l.point_scope.is_empty()
            || l.point_scope.iter().any(|p| !Self::valid(p))
            || l.operations.is_empty()
            || l.operations
                .iter()
                .any(|x| !matches!(x.as_str(), "write" | "start" | "stop" | "relinquish"))
            || l.allowed_bacnet_priorities
                .iter()
                .any(|p| !(1..=16).contains(p))
            || self.leases.contains_key(&l.lease_id)
        {
            return Err(AuthorityError::InvalidLease);
        }
        // Principal lookup must resolve exactly one active Lease for a point. Reject
        // overlapping grants before audit/WAL so multi-point grants stay unambiguous.
        let overlaps_existing = self.leases.values().any(|existing| {
            existing.principal_id == l.principal_id
                && existing.expires_at_ns > now
                && existing.generation == self.generation
                && existing.fencing_epoch == self.epoch
                && !existing.operations.is_disjoint(&l.operations)
                && !existing.point_scope.is_disjoint(&l.point_scope)
        });
        if overlaps_existing {
            return Err(AuthorityError::InvalidLease);
        }
        audit(&l).map_err(|_| AuthorityError::AuditRejected)?;
        self.append(Event::Grant { lease: l })
    }
    pub fn renew<F>(
        &mut self,
        id: &str,
        expires: u64,
        now: u64,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&CommandLease) -> Result<(), ()>,
    {
        let mut l = self
            .leases
            .get(id)
            .cloned()
            .ok_or(AuthorityError::LeaseUnavailable)?;
        if l.generation != self.generation
            || l.fencing_epoch != self.epoch
            || l.expires_at_ns <= now
            || expires <= l.expires_at_ns
            || expires <= now
        {
            return Err(AuthorityError::Fenced);
        }
        l.expires_at_ns = expires;
        audit(&l).map_err(|_| AuthorityError::AuditRejected)?;
        self.append(Event::Renew { lease: l })
    }
    pub fn revoke<F>(&mut self, id: &str, audit: F) -> Result<(), AuthorityError>
    where
        F: FnOnce(&str) -> Result<(), ()>,
    {
        if !self.leases.contains_key(id) {
            return Err(AuthorityError::LeaseUnavailable);
        }
        audit(id).map_err(|_| AuthorityError::AuditRejected)?;
        self.append(Event::Revoke { id: id.into() })
    }
    pub fn acquire_owner<F>(
        &mut self,
        o: PointCommandOwner,
        now: u64,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&PointCommandOwner) -> Result<(), ()>,
    {
        // The durable owner is the physical-write blocker. Check it before
        // lease lookup because revoke/expiry/restart can remove the lease while
        // the BACnet Priority_Array slot remains owned.
        if self.owners.contains_key(&o.point_id) {
            return Err(AuthorityError::OwnerConflict);
        }
        // A durable physical owner remains a blocker after its lease expires,
        // is revoked, or is lost during restart. Never let lease lookup mask it.
        if self.owners.contains_key(&o.point_id) {
            return Err(AuthorityError::OwnerConflict);
        }
        let l = self
            .leases
            .get(&o.lease_id)
            .ok_or(AuthorityError::LeaseUnavailable)?;
        if o.generation != self.generation
            || o.fencing_epoch != self.epoch
            || l.generation != self.generation
            || l.fencing_epoch != self.epoch
            || l.expires_at_ns <= now
            || l.principal_id != o.principal_id
            || !l.point_scope.contains(&o.point_id)
            || !matches!(o.operation.as_str(), "write" | "relinquish")
            || !l.operations.contains(&o.operation)
            || !(1..=16).contains(&o.priority)
            || (o.operation == "write" && !l.allowed_bacnet_priorities.contains(&o.priority))
            || !Self::valid(&o.point_id)
            || !Self::valid(&o.command_id)
        {
            return Err(AuthorityError::Fenced);
        }
        audit(&o).map_err(|_| AuthorityError::AuditRejected)?;
        self.append(Event::Acquire { owner: o })
    }
    /// Atomically replace the exact current point owner after durable audit.
    pub fn transfer_owner<F>(
        &mut self,
        previous: &PointCommandOwner,
        owner: PointCommandOwner,
        now: u64,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&PointCommandOwner, &PointCommandOwner) -> Result<(), ()>,
    {
        if previous.point_id != owner.point_id
            || self.owners.get(&previous.point_id) != Some(previous)
            || previous.generation != self.generation
            || previous.fencing_epoch != self.epoch
        {
            return Err(AuthorityError::OwnerConflict);
        }
        let lease = self
            .leases
            .get(&owner.lease_id)
            .ok_or(AuthorityError::LeaseUnavailable)?;
        if owner.generation != self.generation
            || owner.fencing_epoch != self.epoch
            || lease.generation != self.generation
            || lease.fencing_epoch != self.epoch
            || lease.expires_at_ns <= now
            || lease.principal_id != owner.principal_id
            || !lease.point_scope.contains(&owner.point_id)
            || !matches!(owner.operation.as_str(), "write" | "relinquish")
            || !lease.operations.contains(&owner.operation)
            || !(1..=16).contains(&owner.priority)
            || (owner.operation == "write"
                && !lease.allowed_bacnet_priorities.contains(&owner.priority))
            || !Self::valid(&owner.point_id)
            || !Self::valid(&owner.command_id)
            || owner.command_id == previous.command_id
        {
            return Err(AuthorityError::Fenced);
        }
        audit(previous, &owner).map_err(|_| AuthorityError::AuditRejected)?;
        self.append(Event::Transfer {
            previous: previous.clone(),
            owner,
        })
    }
    /// Legacy release is intentionally disabled: command completion or lease
    /// expiry alone is not proof that the BACnet Priority_Array slot is NULL.
    pub fn release_owner<F>(
        &mut self,
        _point: &str,
        _command: &str,
        _audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&PointCommandOwner) -> Result<(), ()>,
    {
        Err(AuthorityError::Fenced)
    }
    /// Release an owner when the trusted Host proves the command never reached Worker dispatch.
    pub(crate) fn release_owner_before_dispatch<F>(
        &mut self,
        proof: PreDispatchOwnerReleaseProof,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&PointCommandOwner, &PreDispatchOwnerReleaseProof) -> Result<(), ()>,
    {
        if proof.generation != self.generation || proof.fencing_epoch != self.epoch {
            return Err(AuthorityError::Fenced);
        }
        let owner = self
            .owners
            .get(&proof.point_id)
            .filter(|owner| {
                owner.command_id == proof.command_id
                    && owner.generation == proof.generation
                    && owner.fencing_epoch == proof.fencing_epoch
            })
            .cloned()
            .ok_or(AuthorityError::OwnerConflict)?;
        audit(&owner, &proof).map_err(|_| AuthorityError::AuditRejected)?;
        self.append(Event::Release {
            point: proof.point_id,
            command: proof.command_id,
        })
    }
    /// Retire an owner only after an authenticated Worker readback proves NULL
    /// in the exact BACnet Priority_Array slot under the current Station fence.
    pub(crate) fn release_owner_after_readback<F>(
        &mut self,
        proof: BacnetOwnerReadbackProof,
        audit: F,
    ) -> Result<(), AuthorityError>
    where
        F: FnOnce(&PointCommandOwner, &BacnetOwnerReadbackProof) -> Result<(), ()>,
    {
        if proof.generation != self.generation
            || proof.fencing_epoch != self.epoch
            || !proof.slot_is_null
        {
            return Err(AuthorityError::Fenced);
        }
        let owner = self
            .owners
            .get(&proof.point_id)
            .filter(|owner| {
                owner.command_id == proof.owner_command_id && owner.priority == proof.priority_slot
            })
            .cloned()
            .ok_or(AuthorityError::OwnerConflict)?;
        audit(&owner, &proof).map_err(|_| AuthorityError::AuditRejected)?;
        self.append(Event::Release {
            point: proof.point_id,
            command: proof.owner_command_id,
        })
    }
    pub fn active_lease(&self, id: &str, now: u64) -> Option<&CommandLease> {
        self.leases.get(id).filter(|l| {
            l.generation == self.generation
                && l.fencing_epoch == self.epoch
                && l.expires_at_ns > now
        })
    }
    /// Return a Station-admin view of a lease record, including expired grants.
    /// This is deliberately separate from active_lease/admission_snapshot: callers
    /// may use it only after Station-scoped authorization for administrative
    /// revoke/inspection. Stale generations and fencing epochs are never exposed.
    pub fn lease_for_station_admin(&self, id: &str, point: &str) -> Option<&CommandLease> {
        self.leases.get(id).filter(|lease| {
            lease.station_id == self.station
                && lease.generation == self.generation
                && lease.fencing_epoch == self.epoch
                && lease.point_scope.contains(point)
        })
    }
    /// Return one owner-thread snapshot for the requested lease and point. Expired
    /// leases are never surfaced as active; generation and epoch are always included.
    pub fn admission_snapshot(&self, id: &str, point: &str, now: u64) -> CommandAuthoritySnapshot {
        CommandAuthoritySnapshot {
            generation: self.generation,
            fencing_epoch: self.epoch,
            lease: self.active_lease(id, now).cloned(),
            owner: self.owners.get(point).cloned(),
        }
    }
    /// Resolve a lease only when exactly one active grant matches the authenticated
    /// principal and point. Ambiguous grants deliberately produce no lease.
    pub fn admission_snapshot_for_principal(
        &self,
        principal: &str,
        point: &str,
        operation: &str,
        now: u64,
    ) -> CommandAuthoritySnapshot {
        if !matches!(operation, "write" | "relinquish") {
            return CommandAuthoritySnapshot {
                generation: self.generation,
                fencing_epoch: self.epoch,
                lease: None,
                owner: self.owners.get(point).cloned(),
            };
        }
        let mut matches = self.leases.values().filter(|lease| {
            lease.principal_id == principal
                && lease.point_scope.contains(point)
                && lease.operations.contains(operation)
                && lease.generation == self.generation
                && lease.fencing_epoch == self.epoch
                && lease.expires_at_ns > now
        });
        let lease = matches.next().cloned().filter(|_| matches.next().is_none());
        CommandAuthoritySnapshot {
            generation: self.generation,
            fencing_epoch: self.epoch,
            lease,
            owner: self.owners.get(point).cloned(),
        }
    }
    pub fn arbitration_owner(
        &self,
        point: &str,
        operation: &str,
        now: u64,
    ) -> Result<Option<PointCommandOwner>, AuthorityError> {
        if !matches!(operation, "write" | "relinquish") {
            return Err(AuthorityError::InvalidConfiguration);
        }
        let Some(owner) = self.owners.get(point) else {
            return Ok(None);
        };
        let lease_is_active = self.leases.get(&owner.lease_id).is_some_and(|lease| {
            owner.generation == self.generation
                && owner.fencing_epoch == self.epoch
                && lease.generation == self.generation
                && lease.fencing_epoch == self.epoch
                && lease.expires_at_ns > now
                && lease.principal_id == owner.principal_id
                && lease.point_scope.contains(point)
                && lease.operations.contains(&owner.operation)
                && (owner.operation != "write"
                    || lease.allowed_bacnet_priorities.contains(&owner.priority))
        });
        if lease_is_active {
            return Ok(Some(owner.clone()));
        }
        // A stale/expired owner may be surfaced only to an explicit relinquish
        // request. Host Control still requires the authenticated same principal,
        // active relinquish lease and verified NULL readback before release.
        if operation == "relinquish" {
            return Ok(Some(owner.clone()));
        }
        Err(AuthorityError::Fenced)
    }
    pub fn owner(&self, p: &str) -> Option<&PointCommandOwner> {
        self.owners.get(p)
    }
    pub fn fencing_epoch(&self) -> u64 {
        self.epoch
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
}
impl Drop for CommandAuthorityStore {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn legacy_owner_wal_defaults_to_operator_without_changing_serialized_checksum_payload() {
        let legacy = r#"{"point_id":"pt1","command_id":"cmd1","lease_id":"l1","principal_id":"p1","priority":8,"generation":2,"fencing_epoch":3,"operation":"write"}"#;
        let owner: PointCommandOwner = serde_json::from_str(legacy).unwrap();
        assert_eq!(owner.command_priority, CommandPriority::Operator);
        let encoded = serde_json::to_value(&owner).unwrap();
        assert!(encoded.get("command_priority").is_none());

        let fbd = PointCommandOwner {
            command_priority: CommandPriority::Fbd,
            ..owner
        };
        let encoded_fbd = serde_json::to_value(&fbd).unwrap();
        assert_eq!(
            encoded_fbd
                .get("command_priority")
                .and_then(serde_json::Value::as_str),
            Some("fbd")
        );
    }
    #[test]
    fn replay_rejects_checksummed_owner_without_prior_lease() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        {
            let mut store = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            let forged = PointCommandOwner {
                point_id: "pt1".into(),
                command_id: "cmd1".into(),
                lease_id: "missing".into(),
                principal_id: "p1".into(),
                priority: 8,
                command_priority: CommandPriority::Operator,
                generation: 2,
                fencing_epoch: store.fencing_epoch(),
                operation: "write".into(),
            };
            assert_eq!(
                store.append(Event::Acquire { owner: forged }),
                Err(AuthorityError::CorruptJournal)
            );
            assert_eq!(store.owner("pt1"), None);
        }
        // Rejected state transitions are not written: the valid journal remains usable.
        let reopened = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        assert_eq!(reopened.owner("pt1"), None);
    }
    use super::*;
    use tempfile::tempdir;
    fn lease(e: u64) -> CommandLease {
        CommandLease {
            lease_id: "l1".into(),
            principal_id: "p1".into(),
            station_id: "s1".into(),
            point_scope: ["pt1".into()].into_iter().collect(),
            operations: ["write".into()].into_iter().collect(),
            allowed_bacnet_priorities: [8].into_iter().collect(),
            expires_at_ns: 100,
            generation: 2,
            fencing_epoch: e,
        }
    }
    #[test]
    fn arbitration_snapshot_preserves_typed_station_priority_and_fences_expired_owner() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("authority.wal");
        let mut store = CommandAuthorityStore::open(&path, "s1", 2).unwrap();
        let epoch = store.fencing_epoch();
        let mut command_lease = lease(epoch);
        command_lease.expires_at_ns = 50;
        store.grant(command_lease, 1, |_| Ok(())).unwrap();

        let owner = PointCommandOwner {
            point_id: "pt1".into(),
            command_id: "safety-command-1".into(),
            lease_id: "l1".into(),
            principal_id: "p1".into(),
            priority: 8,
            command_priority: CommandPriority::Safety,
            generation: 2,
            fencing_epoch: epoch,
            operation: "write".into(),
        };
        store.acquire_owner(owner.clone(), 2, |_| Ok(())).unwrap();

        let active = store
            .arbitration_owner("pt1", "write", 49)
            .unwrap()
            .unwrap();
        assert_eq!(active.command_priority, CommandPriority::Safety);
        assert_eq!(active.command_id, "safety-command-1");
        assert_eq!(
            store.arbitration_owner("pt1", "write", 50),
            Err(AuthorityError::Fenced)
        );
        // Expiry does not silently erase the durable point owner.
        assert_eq!(store.owner("pt1"), Some(&owner));
    }

    #[test]
    fn admission_snapshot_is_owner_consistent_and_hides_expired_lease() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("authority.wal");
        let mut store = CommandAuthorityStore::open(&path, "s1", 2).unwrap();
        let epoch = store.fencing_epoch();
        let mut command_lease = lease(epoch);
        command_lease.expires_at_ns = 50;
        store.grant(command_lease.clone(), 1, |_| Ok(())).unwrap();

        let active = store.admission_snapshot("l1", "pt1", 49);
        assert_eq!(active.generation, 2);
        assert_eq!(active.fencing_epoch, epoch);
        assert_eq!(active.lease, Some(command_lease));
        assert!(active.owner.is_none());

        let expired = store.admission_snapshot("l1", "pt1", 50);
        assert!(expired.lease.is_none());
    }
    #[test]
    fn station_admin_can_resolve_expired_lease_without_reactivating_admission() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = s.fencing_epoch();
        let mut expired = lease(epoch);
        expired.expires_at_ns = 10;
        s.grant(expired.clone(), 1, |_| Ok(())).unwrap();
        assert_eq!(s.lease_for_station_admin("l1", "pt1"), Some(&expired));
        assert!(s.lease_for_station_admin("l1", "pt2").is_none());
        assert!(s.active_lease("l1", 10).is_none());
        assert!(s.admission_snapshot("l1", "pt1", 10).lease.is_none());
        assert_eq!(
            s.revoke("l1", |_| Err(())),
            Err(AuthorityError::AuditRejected)
        );
        assert!(s.lease_for_station_admin("l1", "pt1").is_some());
        s.revoke("l1", |_| Ok(())).unwrap();
        assert!(s.lease_for_station_admin("l1", "pt1").is_none());
        assert!(s.active_lease("l1", 2).is_none());
    }
    #[test]
    fn station_admin_lookup_hides_fenced_leases() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = s.fencing_epoch();
        s.grant(lease(epoch), 1, |_| Ok(())).unwrap();
        assert!(s.lease_for_station_admin("l1", "pt1").is_some());
        s.append(Event::Fence {
            generation: 3,
            epoch: epoch + 1,
        })
        .unwrap();
        assert!(s.lease_for_station_admin("l1", "pt1").is_none());
    }
    #[test]
    fn principal_admission_snapshot_requires_one_unambiguous_active_write_lease() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = s.fencing_epoch();
        let mut first = lease(epoch);
        first.expires_at_ns = 100;
        first.operations.insert("relinquish".into());
        s.grant(first.clone(), 1, |_| Ok(())).unwrap();

        let unique = s.admission_snapshot_for_principal("p1", "pt1", "write", 50);
        assert_eq!(unique.lease, Some(first.clone()));
        let relinquish = s.admission_snapshot_for_principal("p1", "pt1", "relinquish", 50);
        assert_eq!(relinquish.lease, Some(first.clone()));
        assert!(s
            .admission_snapshot_for_principal("p1", "pt1", "start", 50)
            .lease
            .is_none());
        assert_eq!(unique.generation, 2);
        assert_eq!(unique.fencing_epoch, epoch);

        let mut second = first;
        second.lease_id = "l2".into();
        // A legacy WAL can contain overlapping grants even though the public
        // grant path prevents creating them. Exercise the fail-closed resolver
        // against that replayed state rather than weakening grant validation.
        s.append(Event::Grant { lease: second }).unwrap();
        let ambiguous = s.admission_snapshot_for_principal("p1", "pt1", "write", 50);
        assert!(ambiguous.lease.is_none());
        assert_eq!(ambiguous.generation, 2);
        assert_eq!(ambiguous.fencing_epoch, epoch);

        let wrong_principal = s.admission_snapshot_for_principal("other", "pt1", "write", 50);
        assert!(wrong_principal.lease.is_none());
        let wrong_point = s.admission_snapshot_for_principal("p1", "pt2", "write", 50);
        assert!(wrong_point.lease.is_none());
        let expired = s.admission_snapshot_for_principal("p1", "pt1", "write", 100);
        assert!(expired.lease.is_none());
    }
    #[test]
    fn point_owner_transfer_is_atomic_audited_and_durable() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let (old, new);
        {
            let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            let epoch = s.fencing_epoch();
            s.grant(lease(epoch), 1, |_| Ok(())).unwrap();
            old = PointCommandOwner {
                point_id: "pt1".into(),
                command_id: "cmd1".into(),
                lease_id: "l1".into(),
                principal_id: "p1".into(),
                priority: 8,
                command_priority: CommandPriority::Operator,
                generation: 2,
                fencing_epoch: epoch,
                operation: "write".into(),
            };
            s.acquire_owner(old.clone(), 2, |_| Ok(())).unwrap();
            new = PointCommandOwner {
                command_id: "cmd2".into(),
                ..old.clone()
            };
            assert_eq!(
                s.transfer_owner(&old, new.clone(), 3, |_, _| Err(())),
                Err(AuthorityError::AuditRejected)
            );
            assert_eq!(s.owner("pt1"), Some(&old));
            let stale = PointCommandOwner {
                command_id: "stale".into(),
                ..old.clone()
            };
            assert_eq!(
                s.transfer_owner(&stale, new.clone(), 3, |_, _| Ok(())),
                Err(AuthorityError::OwnerConflict)
            );
            s.transfer_owner(&old, new.clone(), 3, |_, _| Ok(()))
                .unwrap();
            assert_eq!(s.owner("pt1"), Some(&new));
        }
        let reopened = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        assert_eq!(reopened.owner("pt1"), Some(&new));
    }
    #[test]
    fn point_owner_release_requires_current_fence_null_readback_and_audit() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let owner;
        {
            let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            let epoch = s.fencing_epoch();
            s.grant(lease(epoch), 1, |_| Ok(())).unwrap();
            owner = PointCommandOwner {
                point_id: "pt1".into(),
                command_id: "cmd1".into(),
                lease_id: "l1".into(),
                principal_id: "p1".into(),
                priority: 8,
                command_priority: CommandPriority::Operator,
                generation: 2,
                fencing_epoch: epoch,
                operation: "write".into(),
            };
            s.acquire_owner(owner.clone(), 2, |_| Ok(())).unwrap();
            let competing = PointCommandOwner {
                command_id: "cmd2".into(),
                ..owner.clone()
            };
            assert_eq!(
                s.acquire_owner(competing, 3, |_| Ok(())),
                Err(AuthorityError::OwnerConflict)
            );
            assert_eq!(
                s.release_owner("pt1", "cmd1", |_| Ok(())),
                Err(AuthorityError::Fenced)
            );
            let failed_audit = BacnetOwnerReadbackProof::from_verified_worker_readback(
                "pt1".into(),
                "cmd1".into(),
                "relinquish-1".into(),
                "worker-1".into(),
                2,
                epoch,
                8,
                true,
                1,
                3,
            )
            .unwrap();
            assert_eq!(
                s.release_owner_after_readback(failed_audit, |_, _| Err(())),
                Err(AuthorityError::AuditRejected)
            );
            assert_eq!(s.owner("pt1"), Some(&owner));
        }
        {
            let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            assert_eq!(s.owner("pt1"), Some(&owner));
            assert_eq!(
                s.arbitration_owner("pt1", "write", 4),
                Err(AuthorityError::Fenced)
            );
            let proof = BacnetOwnerReadbackProof::from_verified_worker_readback(
                "pt1".into(),
                "cmd1".into(),
                "relinquish-1".into(),
                "worker-1".into(),
                2,
                s.fencing_epoch(),
                8,
                true,
                2,
                5,
            )
            .unwrap();
            s.release_owner_after_readback(proof, |released, proof| {
                if released == &owner && proof.worker_id == "worker-1" {
                    Ok(())
                } else {
                    Err(())
                }
            })
            .unwrap();
            assert_eq!(s.owner("pt1"), None);
        }
        let reopened = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        assert_eq!(reopened.owner("pt1"), None);
    }
    #[test]
    fn revoking_or_expiring_operator_lease_keeps_physical_owner_blocked() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = s.fencing_epoch();
        let mut grant = lease(epoch);
        grant.expires_at_ns = 10;
        s.grant(grant, 1, |_| Ok(())).unwrap();
        let owner = PointCommandOwner {
            point_id: "pt1".into(),
            command_id: "cmd1".into(),
            lease_id: "l1".into(),
            principal_id: "p1".into(),
            priority: 8,
            command_priority: CommandPriority::Operator,
            generation: 2,
            fencing_epoch: epoch,
            operation: "write".into(),
        };
        s.acquire_owner(owner.clone(), 2, |_| Ok(())).unwrap();
        assert_eq!(
            s.arbitration_owner("pt1", "write", 10),
            Err(AuthorityError::Fenced)
        );
        assert_eq!(
            s.revoke("l1", |_| Err(())),
            Err(AuthorityError::AuditRejected)
        );
        assert_eq!(s.owner("pt1"), Some(&owner));
        s.revoke("l1", |_| Ok(())).unwrap();
        let snapshot = s.admission_snapshot_for_principal("p1", "pt1", "write", 3);
        assert!(snapshot.lease.is_none());
        assert_eq!(snapshot.owner, Some(owner.clone()));
        assert_eq!(
            s.arbitration_owner("pt1", "write", 3),
            Err(AuthorityError::Fenced)
        );
        let replacement = PointCommandOwner {
            command_id: "cmd2".into(),
            ..owner.clone()
        };
        assert_eq!(
            s.acquire_owner(replacement, 4, |_| Ok(())),
            Err(AuthorityError::OwnerConflict)
        );
        assert_eq!(s.owner("pt1"), Some(&owner));
    }

    #[test]
    fn station_restart_requires_current_fence_and_null_priority_array_readback_to_release_owner() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let owner;
        {
            let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            let epoch = s.fencing_epoch();
            s.grant(lease(epoch), 1, |_| Ok(())).unwrap();
            owner = PointCommandOwner {
                point_id: "pt1".into(),
                command_id: "cmd1".into(),
                lease_id: "l1".into(),
                principal_id: "p1".into(),
                priority: 8,
                command_priority: CommandPriority::Operator,
                generation: 2,
                fencing_epoch: epoch,
                operation: "write".into(),
            };
            s.acquire_owner(owner.clone(), 2, |_| Ok(())).unwrap();
        }
        {
            let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            assert_eq!(s.owner("pt1"), Some(&owner));
            assert_eq!(
                s.arbitration_owner("pt1", "write", 3),
                Err(AuthorityError::Fenced)
            );
            let replacement = PointCommandOwner {
                command_id: "cmd2".into(),
                ..owner.clone()
            };
            assert_eq!(
                s.acquire_owner(replacement, 4, |_| Ok(())),
                Err(AuthorityError::OwnerConflict)
            );
            assert_eq!(
                s.release_owner("pt1", "cmd1", |_| Ok(())),
                Err(AuthorityError::Fenced)
            );
            assert_eq!(
                BacnetOwnerReadbackProof::from_verified_worker_readback(
                    "pt1".into(),
                    "cmd1".into(),
                    "relinquish-1".into(),
                    "worker-1".into(),
                    2,
                    s.fencing_epoch(),
                    8,
                    false,
                    1,
                    5
                ),
                Err(AuthorityError::InvalidOwner),
                "a non-NULL Priority_Array slot can never authorize release"
            );
            let bad = BacnetOwnerReadbackProof::from_verified_worker_readback(
                "pt1".into(),
                "cmd1".into(),
                "relinquish-1".into(),
                "worker-1".into(),
                2,
                s.fencing_epoch(),
                7,
                true,
                1,
                5,
            )
            .unwrap();
            assert_eq!(
                s.release_owner_after_readback(bad, |_, _| Ok(())),
                Err(AuthorityError::OwnerConflict)
            );
            let stale = BacnetOwnerReadbackProof::from_verified_worker_readback(
                "pt1".into(),
                "cmd1".into(),
                "relinquish-2".into(),
                "worker-1".into(),
                2,
                s.fencing_epoch().saturating_sub(1),
                8,
                true,
                2,
                6,
            )
            .unwrap();
            assert_eq!(
                s.release_owner_after_readback(stale, |_, _| Ok(())),
                Err(AuthorityError::Fenced)
            );
            let proof = BacnetOwnerReadbackProof::from_verified_worker_readback(
                "pt1".into(),
                "cmd1".into(),
                "relinquish-2".into(),
                "worker-1".into(),
                2,
                s.fencing_epoch(),
                8,
                true,
                2,
                6,
            )
            .unwrap();
            s.release_owner_after_readback(proof, |released, proof| {
                if released.command_id == "cmd1" && proof.worker_id == "worker-1" {
                    Ok(())
                } else {
                    Err(())
                }
            })
            .unwrap();
            assert_eq!(s.owner("pt1"), None);
        }
    }
    #[test]
    fn predispatch_release_requires_exact_station_fenced_abort_proof_and_audit() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let mut store = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = store.fencing_epoch();
        store.grant(lease(epoch), 1, |_| Ok(())).unwrap();
        let owner = PointCommandOwner {
            point_id: "pt1".into(),
            command_id: "cmd-before-dispatch".into(),
            lease_id: "l1".into(),
            principal_id: "p1".into(),
            priority: 8,
            command_priority: CommandPriority::Operator,
            generation: 2,
            fencing_epoch: epoch,
            operation: "write".into(),
        };
        store.acquire_owner(owner.clone(), 2, |_| Ok(())).unwrap();
        let proof = PreDispatchOwnerReleaseProof::from_host_pre_dispatch_abort(
            "pt1".into(),
            "cmd-before-dispatch".into(),
            "worker-1".into(),
            2,
            epoch,
            7,
        )
        .unwrap();
        assert_eq!(
            store.release_owner_before_dispatch(proof.clone(), |_, _| Err(())),
            Err(AuthorityError::AuditRejected)
        );
        assert_eq!(store.owner("pt1"), Some(&owner));
        store
            .release_owner_before_dispatch(proof, |released, proof| {
                if released == &owner && proof.reservation_sequence == 7 {
                    Ok(())
                } else {
                    Err(())
                }
            })
            .unwrap();
        assert_eq!(store.owner("pt1"), None);
    }

    #[test]
    fn stale_owner_is_visible_only_to_explicit_relinquish_arb() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let owner;
        {
            let mut store = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            let epoch = store.fencing_epoch();
            store.grant(lease(epoch), 1, |_| Ok(())).unwrap();
            owner = PointCommandOwner {
                point_id: "pt1".into(),
                command_id: "cmd1".into(),
                lease_id: "l1".into(),
                principal_id: "p1".into(),
                priority: 8,
                command_priority: CommandPriority::Operator,
                generation: 2,
                fencing_epoch: epoch,
                operation: "write".into(),
            };
            store.acquire_owner(owner.clone(), 2, |_| Ok(())).unwrap();
        }
        let store = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        assert_eq!(
            store.arbitration_owner("pt1", "write", 3),
            Err(AuthorityError::Fenced)
        );
        assert_eq!(
            store.arbitration_owner("pt1", "relinquish", 3),
            Ok(Some(owner))
        );
    }

    #[test]
    fn relinquish_owner_does_not_require_current_priority_delegation() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        {
            let mut store = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            let epoch = store.fencing_epoch();
            let mut l = lease(epoch);
            l.operations = ["relinquish".to_owned()].into_iter().collect();
            l.allowed_bacnet_priorities.clear();
            store.grant(l, 1, |_| Ok(())).unwrap();
            let owner = PointCommandOwner {
                point_id: "pt1".into(),
                command_id: "release-cmd".into(),
                lease_id: "l1".into(),
                principal_id: "p1".into(),
                priority: 8,
                command_priority: CommandPriority::Operator,
                generation: 2,
                fencing_epoch: epoch,
                operation: "relinquish".into(),
            };
            store.acquire_owner(owner.clone(), 2, |_| Ok(())).unwrap();
            assert_eq!(store.owner("pt1"), Some(&owner));
        }
        // Replay must validate the relinquish owner event before the restart fence.
        // Restart fences the lease but must preserve the physical owner as a blocker.
        let reopened = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        assert_eq!(
            reopened
                .owner("pt1")
                .as_ref()
                .map(|owner| owner.command_id.as_str()),
            Some("release-cmd")
        );
        assert_eq!(
            reopened.arbitration_owner("pt1", "write", 3),
            Err(AuthorityError::Fenced)
        );
    }
    #[test]
    fn bacnet_point_owner_requires_the_exact_peer_lease_principal() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("authority.wal");
        let mut store = CommandAuthorityStore::open(&path, "s1", 2).unwrap();
        let epoch = store.fencing_epoch();
        store.grant(lease(epoch), 1, |_| Ok(())).unwrap();

        let owner = PointCommandOwner {
            point_id: "pt1".into(),
            command_id: "bacnet-write-1".into(),
            lease_id: "l1".into(),
            principal_id: "peer:ahu-east".into(),
            priority: 8,
            command_priority: CommandPriority::Operator,
            generation: 2,
            fencing_epoch: epoch,
            operation: "write".into(),
        };
        let mut audit_called = false;
        assert_eq!(
            store.acquire_owner(owner.clone(), 2, |_| {
                audit_called = true;
                Ok(())
            }),
            Err(AuthorityError::Fenced),
            "a BACnet peer principal must not borrow another operator's Station lease"
        );
        assert!(
            !audit_called,
            "a principal mismatch must be rejected before the audit/WAL transition"
        );
        assert_eq!(store.owner("pt1"), None);

        let authorized = PointCommandOwner {
            principal_id: "p1".into(),
            ..owner
        };
        store
            .acquire_owner(authorized.clone(), 2, |record| {
                assert_eq!(record, &authorized);
                Ok(())
            })
            .unwrap();
        assert_eq!(store.owner("pt1"), Some(&authorized));
    }

    #[test]
    fn restart_invalidates_old_lease() {
        let d = tempdir().unwrap();
        let p = d.path().join("a.wal");
        let e;
        {
            let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            e = s.fencing_epoch();
            s.grant(lease(e), 1, |_| Ok(())).unwrap();
        }
        let s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        assert!(s.fencing_epoch() > e);
        assert!(s.active_lease("l1", 2).is_none());
    }
    #[test]
    fn audit_failure_denies_grant() {
        let d = tempdir().unwrap();
        let p = d.path().join("a.wal");
        let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let l = lease(s.fencing_epoch());
        assert_eq!(
            s.grant(l, 1, |_| Err(())),
            Err(AuthorityError::AuditRejected)
        );
        assert!(s.active_lease("l1", 2).is_none());
    }
    #[test]
    fn grant_rejects_overlapping_active_lease_for_same_principal_before_audit() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = s.fencing_epoch();
        let mut first = lease(epoch);
        first.point_scope = ["pt1".to_owned(), "pt2".to_owned()].into_iter().collect();
        s.grant(first, 1, |_| Ok(())).unwrap();
        let mut overlapping = lease(epoch);
        overlapping.lease_id = "l2".into();
        overlapping.point_scope = ["pt2".to_owned(), "pt3".to_owned()].into_iter().collect();
        let mut audit_called = false;
        assert_eq!(
            s.grant(overlapping, 2, |_| {
                audit_called = true;
                Ok(())
            }),
            Err(AuthorityError::InvalidLease)
        );
        assert!(
            !audit_called,
            "rejected overlapping grant must not append an audit event"
        );
        assert!(s
            .admission_snapshot_for_principal("p1", "pt2", "write", 2)
            .lease
            .is_some());
        assert!(s
            .admission_snapshot_for_principal("p1", "pt3", "write", 2)
            .lease
            .is_none());
    }
    #[test]
    fn expired_or_disjoint_leases_do_not_block_new_grants() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let mut s = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = s.fencing_epoch();
        let mut expired = lease(epoch);
        expired.expires_at_ns = 2;
        s.grant(expired, 1, |_| Ok(())).unwrap();
        let mut next = lease(epoch);
        next.lease_id = "l2".into();
        next.point_scope = ["pt2".to_owned()].into_iter().collect();
        s.grant(next, 2, |_| Ok(())).unwrap();
        let mut third = lease(epoch);
        third.lease_id = "l3".into();
        third.point_scope = ["pt1".to_owned()].into_iter().collect();
        s.grant(third, 3, |_| Ok(())).unwrap();
        let mut disjoint_operation = lease(epoch);
        disjoint_operation.lease_id = "l4".into();
        disjoint_operation.point_scope = ["pt1".to_owned()].into_iter().collect();
        disjoint_operation.operations = ["relinquish".to_owned()].into_iter().collect();
        disjoint_operation.allowed_bacnet_priorities.clear();
        s.grant(disjoint_operation, 4, |_| Ok(())).unwrap();
        assert!(s
            .admission_snapshot_for_principal("p1", "pt1", "write", 4)
            .lease
            .is_some());
        assert!(s
            .admission_snapshot_for_principal("p1", "pt1", "relinquish", 4)
            .lease
            .is_some());
    }

    #[test]
    fn write_lease_can_resolve_its_owned_slot_for_relinquish_without_new_priority_grant() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let mut store = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = store.fencing_epoch();
        let mut grant = lease(epoch);
        grant.operations.insert("relinquish".to_owned());
        store.grant(grant.clone(), 1, |_| Ok(())).unwrap();
        let owner = PointCommandOwner {
            point_id: "pt1".into(),
            command_id: "write-command".into(),
            lease_id: "l1".into(),
            principal_id: "p1".into(),
            priority: 8,
            command_priority: CommandPriority::Operator,
            generation: 2,
            fencing_epoch: epoch,
            operation: "write".into(),
        };
        store.acquire_owner(owner.clone(), 2, |_| Ok(())).unwrap();

        let relinquish = store.admission_snapshot_for_principal("p1", "pt1", "relinquish", 3);
        assert_eq!(relinquish.lease, Some(grant));
        assert_eq!(relinquish.owner, Some(owner.clone()));
        assert_eq!(owner.operation, "write");
        assert_eq!(owner.priority, 8);
        assert!(relinquish
            .lease
            .as_ref()
            .unwrap()
            .allowed_bacnet_priorities
            .contains(&8));
    }

    #[test]
    fn point_owner_pre_dispatch_rollback_restores_previous_owner_atomically_and_durably() {
        let d = tempdir().unwrap();
        let p = d.path().join("authority.wal");
        let previous;
        let replacement;
        {
            let mut store = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
            let epoch = store.fencing_epoch();
            store.grant(lease(epoch), 1, |_| Ok(())).unwrap();
            previous = PointCommandOwner {
                point_id: "pt1".into(),
                command_id: "cmd-before".into(),
                lease_id: "l1".into(),
                principal_id: "p1".into(),
                priority: 8,
                command_priority: CommandPriority::Operator,
                generation: 2,
                fencing_epoch: epoch,
                operation: "write".into(),
            };
            replacement = PointCommandOwner {
                command_id: "cmd-rejected".into(),
                ..previous.clone()
            };
            store
                .acquire_owner(previous.clone(), 2, |_| Ok(()))
                .unwrap();
            store
                .transfer_owner(&previous, replacement.clone(), 3, |_, _| Ok(()))
                .unwrap();

            // An audit failure must leave the replacement owner intact.
            assert_eq!(
                store.transfer_owner(&replacement, previous.clone(), 4, |_, _| Err(())),
                Err(AuthorityError::AuditRejected)
            );
            assert_eq!(store.owner("pt1"), Some(&replacement));

            // A stale caller cannot roll back a concurrently changed owner.
            let mut audit_called = false;
            assert_eq!(
                store.transfer_owner(&previous, replacement.clone(), 4, |_, _| {
                    audit_called = true;
                    Ok(())
                }),
                Err(AuthorityError::OwnerConflict)
            );
            assert!(!audit_called);
            assert_eq!(store.owner("pt1"), Some(&replacement));

            // The actual rollback is one audited reverse Transfer WAL event.
            store
                .transfer_owner(&replacement, previous.clone(), 5, |old, restored| {
                    assert_eq!(old, &replacement);
                    assert_eq!(restored, &previous);
                    Ok(())
                })
                .unwrap();
            assert_eq!(store.owner("pt1"), Some(&previous));
        }
        let reopened = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        assert_eq!(reopened.owner("pt1"), Some(&previous));
    }

    #[test]
    fn point_owner_rollback_rejects_expired_previous_lease() {
        let d = tempdir().unwrap();
        let p = d.path().join("expired-rollback.wal");
        let mut store = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = store.fencing_epoch();
        let mut store = CommandAuthorityStore::open(&p, "s1", 2).unwrap();
        let epoch = store.fencing_epoch();
        let previous = PointCommandOwner {
            point_id: "pt1".into(),
            command_id: "cmd-before".into(),
            lease_id: "l1".into(),
            principal_id: "p1".into(),
            priority: 8,
            command_priority: CommandPriority::Operator,
            generation: 2,
            fencing_epoch: epoch,
            operation: "write".into(),
        };
        let replacement = PointCommandOwner {
            command_id: "cmd-rejected".into(),
            lease_id: "l2".into(),
            principal_id: "p2".into(),
            ..previous.clone()
        };
        let mut previous_lease = lease(epoch);
        previous_lease.expires_at_ns = 100;
        store.grant(previous_lease, 1, |_| Ok(())).unwrap();
        let mut replacement_lease = lease(epoch);
        replacement_lease.lease_id = "l2".into();
        replacement_lease.principal_id = "p2".into();
        replacement_lease.expires_at_ns = 1_000;
        store.grant(replacement_lease, 1, |_| Ok(())).unwrap();
        store
            .acquire_owner(previous.clone(), 2, |_| Ok(()))
            .unwrap();
        store
            .transfer_owner(&previous, replacement.clone(), 3, |_, _| Ok(()))
            .unwrap();

        // At t=101 the replacement is still authorized, but the prior owner's
        // lease has expired. Reverse transfer must fail closed and keep replacement.
        assert_eq!(
            store.transfer_owner(&replacement, previous.clone(), 101, |_, _| Ok(())),
            Err(AuthorityError::Fenced)
        );
        assert_eq!(store.owner("pt1"), Some(&replacement));
    }
}

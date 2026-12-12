//! Station-owned physical command admission and outcome tracking.
//!
//! This module deliberately stops before protocol dispatch. Only admitted commands
//! may be handed to the Supervisor/Worker command transport. Device ACK/NACK and
//! independent physical readback are recorded as separate facts.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const DEFAULT_COMMAND_QUEUE_CAPACITY: usize = 256;
pub const MAX_TRACKED_COMMANDS: usize = 4096;
pub const MAX_COMMAND_ID_BYTES: usize = 128;
pub const MAX_POINT_ID_BYTES: usize = 128;
pub const MAX_OWNER_ID_BYTES: usize = 128;
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandQuality {
    Good,
    Uncertain,
    Bad,
    CommLost,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandRequest {
    pub command_id: String,
    pub idempotency_key: String,
    pub point_id: String,
    pub owner_id: String,
    pub value: Value,
    pub priority: u8,
    pub generation: u64,
    pub epoch: u64,
    pub expected_point_sequence: u64,
    pub deadline_monotonic_ns: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessLease {
    pub owner_id: String,
    pub expires_at_monotonic_ns: u64,
    pub allowed_points: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandPointState {
    pub generation: u64,
    pub sequence: u64,
    pub observed_value: Option<Value>,
    pub quality: CommandQuality,
    pub writable: bool,
    pub interlock_permitted: bool,
    /// Highest priority currently owning the point (lower numeric value wins,
    /// matching BACnet priority semantics). Equal priority is only accepted
    /// for the same owner.
    pub winning_priority: Option<u8>,
    pub winning_owner: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceAcknowledgement {
    Ack,
    Nack,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CommandOutcome {
    Queued,
    Dispatched,
    DeviceAck,
    DeviceNack,
    ReadbackMatched { sequence: u64 },
    ReadbackMismatch { sequence: u64 },
    Expired,
    TimedOut,
    RejectedBeforeDispatch(CommandReject),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandReject {
    InvalidIdentifier,
    InvalidGeneration,
    InvalidEpoch,
    InvalidDeadline,
    InvalidPriority,
    DuplicateCommandId,
    DuplicateIdempotencyKey,
    MissingLease,
    LeaseExpired,
    PointNotAuthorized,
    UnknownPoint,
    StaleGeneration { expected: u64, received: u64 },
    StalePointSequence { expected: u64, received: u64 },
    PointNotWritable,
    PointQualityNotGood,
    InterlockDenied,
    PriorityLost,
    QueueFull,
    UnknownCommand,
    InvalidTransition,
    ReadbackPointMismatch,
    OwnershipNotHeld,
    OwnershipBusy,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandRecord {
    pub request: CommandRequest,
    pub outcome: CommandOutcome,
    pub device_acknowledgement: Option<DeviceAcknowledgement>,
    pub readback_value: Option<Value>,
}

pub struct CommandEngine {
    generation: u64,
    epoch: u64,
    queue_capacity: usize,
    leases: BTreeMap<String, AccessLease>,
    points: BTreeMap<String, CommandPointState>,
    queue: VecDeque<String>,
    records: BTreeMap<String, CommandRecord>,
    record_order: VecDeque<String>,
    idempotency: BTreeMap<String, String>,
}

impl CommandEngine {
    pub fn new(generation: u64, epoch: u64, queue_capacity: usize) -> Result<Self, CommandReject> {
        if generation == 0 {
            return Err(CommandReject::InvalidGeneration);
        }
        if epoch == 0 {
            return Err(CommandReject::InvalidEpoch);
        }
        if queue_capacity == 0 {
            return Err(CommandReject::QueueFull);
        }
        Ok(Self {
            generation,
            epoch,
            queue_capacity,
            leases: BTreeMap::new(),
            points: BTreeMap::new(),
            queue: VecDeque::new(),
            records: BTreeMap::new(),
            record_order: VecDeque::new(),
            idempotency: BTreeMap::new(),
        })
    }

    pub fn install_lease(&mut self, lease: AccessLease) -> Result<(), CommandReject> {
        if !valid_id(&lease.owner_id, MAX_OWNER_ID_BYTES)
            || lease.expires_at_monotonic_ns == 0
            || lease.allowed_points.is_empty()
            || lease
                .allowed_points
                .iter()
                .any(|id| !valid_id(id, MAX_POINT_ID_BYTES))
        {
            return Err(CommandReject::InvalidIdentifier);
        }
        self.leases.insert(lease.owner_id.clone(), lease);
        Ok(())
    }

    pub fn revoke_lease(&mut self, owner_id: &str) -> bool {
        self.leases.remove(owner_id).is_some()
    }

    /// Relinquish a point's priority ownership after lease and fencing checks.
    pub fn relinquish_point(
        &mut self,
        owner_id: &str,
        point_id: &str,
        generation: u64,
        epoch: u64,
        now_monotonic_ns: u64,
    ) -> Result<(), CommandReject> {
        if generation != self.generation {
            return Err(CommandReject::StaleGeneration {
                expected: self.generation,
                received: generation,
            });
        }
        if epoch != self.epoch {
            return Err(CommandReject::InvalidEpoch);
        }
        let lease = self
            .leases
            .get(owner_id)
            .ok_or(CommandReject::MissingLease)?;
        if lease.expires_at_monotonic_ns <= now_monotonic_ns {
            return Err(CommandReject::LeaseExpired);
        }
        if !lease.allowed_points.contains(point_id) {
            return Err(CommandReject::PointNotAuthorized);
        }
        let point = self
            .points
            .get(point_id)
            .ok_or(CommandReject::UnknownPoint)?;
        if point.winning_owner.as_deref() != Some(owner_id) {
            return Err(CommandReject::OwnershipNotHeld);
        }
        if self.records.values().any(|record| {
            record.request.point_id == point_id
                && record.request.owner_id == owner_id
                && matches!(
                    record.outcome,
                    CommandOutcome::Queued | CommandOutcome::Dispatched | CommandOutcome::DeviceAck
                )
        }) {
            return Err(CommandReject::OwnershipBusy);
        }
        let point = self
            .points
            .get_mut(point_id)
            .ok_or(CommandReject::UnknownPoint)?;
        point.winning_owner = None;
        point.winning_priority = None;
        Ok(())
    }

    fn prune_terminal_records(&mut self) {
        while self.records.len() >= MAX_TRACKED_COMMANDS {
            let Some(index) = self.record_order.iter().position(|id| {
                self.records
                    .get(id)
                    .is_some_and(|record| is_terminal(&record.outcome))
            }) else {
                break;
            };
            let command_id = self
                .record_order
                .remove(index)
                .expect("record index exists");
            if let Some(record) = self.records.remove(&command_id) {
                self.idempotency.remove(&record.request.idempotency_key);
            }
        }
    }

    pub fn register_point(
        &mut self,
        point_id: String,
        state: CommandPointState,
    ) -> Result<(), CommandReject> {
        if !valid_id(&point_id, MAX_POINT_ID_BYTES) {
            return Err(CommandReject::InvalidIdentifier);
        }
        if state.generation != self.generation {
            return Err(CommandReject::StaleGeneration {
                expected: self.generation,
                received: state.generation,
            });
        }
        if state.sequence == 0 {
            return Err(CommandReject::StalePointSequence {
                expected: 1,
                received: 0,
            });
        }
        self.points.insert(point_id, state);
        Ok(())
    }

    /// Re-fence the engine on a new activated Station Artifact generation/epoch.
    /// Pending commands are invalidated; callers must not replay physical writes.
    pub fn activate_generation(
        &mut self,
        generation: u64,
        epoch: u64,
    ) -> Result<(), CommandReject> {
        if generation <= self.generation {
            return Err(CommandReject::StaleGeneration {
                expected: self.generation.saturating_add(1),
                received: generation,
            });
        }
        if epoch < self.epoch || epoch == 0 {
            return Err(CommandReject::InvalidEpoch);
        }
        self.generation = generation;
        self.epoch = epoch;
        while let Some(command_id) = self.queue.pop_front() {
            if let Some(record) = self.records.get_mut(&command_id) {
                record.outcome =
                    CommandOutcome::RejectedBeforeDispatch(CommandReject::StaleGeneration {
                        expected: generation,
                        received: record.request.generation,
                    });
            }
        }
        self.leases.clear();
        self.points.clear();
        Ok(())
    }

    pub fn submit(
        &mut self,
        request: CommandRequest,
        now_monotonic_ns: u64,
    ) -> Result<(), CommandReject> {
        if !valid_id(&request.command_id, MAX_COMMAND_ID_BYTES)
            || !valid_id(&request.idempotency_key, MAX_IDEMPOTENCY_KEY_BYTES)
            || !valid_id(&request.point_id, MAX_POINT_ID_BYTES)
            || !valid_id(&request.owner_id, MAX_OWNER_ID_BYTES)
        {
            return Err(CommandReject::InvalidIdentifier);
        }
        if request.generation != self.generation {
            return Err(CommandReject::StaleGeneration {
                expected: self.generation,
                received: request.generation,
            });
        }
        if request.epoch != self.epoch {
            return Err(CommandReject::InvalidEpoch);
        }
        if request.deadline_monotonic_ns <= now_monotonic_ns {
            return Err(CommandReject::InvalidDeadline);
        }
        if !(1..=16).contains(&request.priority) {
            return Err(CommandReject::InvalidPriority);
        }
        if self.records.contains_key(&request.command_id) {
            return Err(CommandReject::DuplicateCommandId);
        }
        if self.idempotency.contains_key(&request.idempotency_key) {
            return Err(CommandReject::DuplicateIdempotencyKey);
        }
        let lease = self
            .leases
            .get(&request.owner_id)
            .ok_or(CommandReject::MissingLease)?;
        if lease.expires_at_monotonic_ns <= now_monotonic_ns
            || lease.expires_at_monotonic_ns < request.deadline_monotonic_ns
        {
            return Err(CommandReject::LeaseExpired);
        }
        if !lease.allowed_points.contains(&request.point_id) {
            return Err(CommandReject::PointNotAuthorized);
        }
        let point = self
            .points
            .get(&request.point_id)
            .ok_or(CommandReject::UnknownPoint)?;
        if point.generation != request.generation {
            return Err(CommandReject::StaleGeneration {
                expected: point.generation,
                received: request.generation,
            });
        }
        if point.sequence != request.expected_point_sequence {
            return Err(CommandReject::StalePointSequence {
                expected: point.sequence,
                received: request.expected_point_sequence,
            });
        }
        if !point.writable {
            return Err(CommandReject::PointNotWritable);
        }
        if point.quality != CommandQuality::Good {
            return Err(CommandReject::PointQualityNotGood);
        }
        if !point.interlock_permitted {
            return Err(CommandReject::InterlockDenied);
        }
        if let Some(priority) = point.winning_priority {
            if request.priority > priority
                || (request.priority == priority
                    && point.winning_owner.as_deref() != Some(request.owner_id.as_str()))
            {
                return Err(CommandReject::PriorityLost);
            }
        }
        if self.queue.len() >= self.queue_capacity {
            return Err(CommandReject::QueueFull);
        }
        self.prune_terminal_records();
        if self.records.len() >= MAX_TRACKED_COMMANDS {
            return Err(CommandReject::QueueFull);
        }
        if let Some(point) = self.points.get_mut(&request.point_id) {
            point.winning_priority = Some(request.priority);
            point.winning_owner = Some(request.owner_id.clone());
        }
        let command_id = request.command_id.clone();
        self.idempotency
            .insert(request.idempotency_key.clone(), command_id.clone());
        self.records.insert(
            command_id.clone(),
            CommandRecord {
                request,
                outcome: CommandOutcome::Queued,
                device_acknowledgement: None,
                readback_value: None,
            },
        );
        self.record_order.push_back(command_id.clone());
        self.queue.push_back(command_id);
        Ok(())
    }

    /// The transport adapter may dispatch only commands returned here.
    /// No C Worker process or protocol socket is accessed by this module.
    pub fn take_next_for_dispatch(&mut self, now_monotonic_ns: u64) -> Option<CommandRecord> {
        while let Some(command_id) = self.queue.pop_front() {
            let record = self.records.get_mut(&command_id)?;
            if record.request.deadline_monotonic_ns <= now_monotonic_ns {
                record.outcome = CommandOutcome::Expired;
                continue;
            }
            let rejection = self
                .leases
                .get(&record.request.owner_id)
                .filter(|lease| {
                    lease.expires_at_monotonic_ns > now_monotonic_ns
                        && lease.expires_at_monotonic_ns >= record.request.deadline_monotonic_ns
                        && lease.allowed_points.contains(&record.request.point_id)
                })
                .ok_or(CommandReject::LeaseExpired)
                .and_then(|_| {
                    let point = self
                        .points
                        .get(&record.request.point_id)
                        .ok_or(CommandReject::UnknownPoint)?;
                    if point.generation != self.generation
                        || record.request.generation != self.generation
                    {
                        return Err(CommandReject::StaleGeneration {
                            expected: self.generation,
                            received: record.request.generation,
                        });
                    }
                    if record.request.epoch != self.epoch {
                        return Err(CommandReject::InvalidEpoch);
                    }
                    if point.sequence != record.request.expected_point_sequence {
                        return Err(CommandReject::StalePointSequence {
                            expected: point.sequence,
                            received: record.request.expected_point_sequence,
                        });
                    }
                    if !point.writable {
                        return Err(CommandReject::PointNotWritable);
                    }
                    if point.quality != CommandQuality::Good {
                        return Err(CommandReject::PointQualityNotGood);
                    }
                    if !point.interlock_permitted {
                        return Err(CommandReject::InterlockDenied);
                    }
                    if let Some(priority) = point.winning_priority {
                        if record.request.priority > priority
                            || (record.request.priority == priority
                                && point.winning_owner.as_deref()
                                    != Some(record.request.owner_id.as_str()))
                        {
                            return Err(CommandReject::PriorityLost);
                        }
                    }
                    Ok(())
                });
            if let Err(reason) = rejection {
                record.outcome = CommandOutcome::RejectedBeforeDispatch(reason);
                continue;
            }
            record.outcome = CommandOutcome::Dispatched;
            return Some(record.clone());
        }
        None
    }

    /// Mark an in-flight command timed out. Late ACK/readback is rejected
    /// because the command is no longer in an acknowledgement-waiting state.
    pub fn expire_inflight(
        &mut self,
        command_id: &str,
        now_monotonic_ns: u64,
    ) -> Result<(), CommandReject> {
        let record = self
            .records
            .get_mut(command_id)
            .ok_or(CommandReject::UnknownCommand)?;
        if !matches!(
            record.outcome,
            CommandOutcome::Dispatched | CommandOutcome::DeviceAck
        ) {
            return Err(CommandReject::InvalidTransition);
        }
        if now_monotonic_ns < record.request.deadline_monotonic_ns {
            return Err(CommandReject::InvalidDeadline);
        }
        record.outcome = CommandOutcome::TimedOut;
        Ok(())
    }

    pub fn record_device_acknowledgement(
        &mut self,
        command_id: &str,
        acknowledgement: DeviceAcknowledgement,
    ) -> Result<(), CommandReject> {
        let record = self
            .records
            .get_mut(command_id)
            .ok_or(CommandReject::UnknownCommand)?;
        if record.outcome != CommandOutcome::Dispatched {
            return Err(CommandReject::InvalidTransition);
        }
        if record.request.generation != self.generation {
            return Err(CommandReject::StaleGeneration {
                expected: self.generation,
                received: record.request.generation,
            });
        }
        if record.request.epoch != self.epoch {
            return Err(CommandReject::InvalidEpoch);
        }
        record.device_acknowledgement = Some(acknowledgement);
        record.outcome = match acknowledgement {
            DeviceAcknowledgement::Ack => CommandOutcome::DeviceAck,
            DeviceAcknowledgement::Nack => CommandOutcome::DeviceNack,
        };
        Ok(())
    }

    /// Independent point telemetry/readback must call this method. A protocol
    /// ACK alone never marks a command as physically complete.
    pub fn record_readback(
        &mut self,
        command_id: &str,
        point_id: &str,
        generation: u64,
        value: Value,
        sequence: u64,
    ) -> Result<(), CommandReject> {
        let record = self
            .records
            .get(command_id)
            .ok_or(CommandReject::UnknownCommand)?;
        if record.outcome != CommandOutcome::DeviceAck {
            return Err(CommandReject::InvalidTransition);
        }
        if point_id != record.request.point_id {
            return Err(CommandReject::ReadbackPointMismatch);
        }
        if generation != record.request.generation {
            return Err(CommandReject::StaleGeneration {
                expected: record.request.generation,
                received: generation,
            });
        }
        let point = self
            .points
            .get(point_id)
            .ok_or(CommandReject::UnknownPoint)?;
        if point.generation != generation {
            return Err(CommandReject::StaleGeneration {
                expected: point.generation,
                received: generation,
            });
        }
        if sequence <= record.request.expected_point_sequence || sequence <= point.sequence {
            return Err(CommandReject::StalePointSequence {
                expected: point.sequence.saturating_add(1),
                received: sequence,
            });
        }
        let matches = record.request.value == value;
        let record = self
            .records
            .get_mut(command_id)
            .ok_or(CommandReject::UnknownCommand)?;
        record.readback_value = Some(value.clone());
        record.outcome = if matches {
            CommandOutcome::ReadbackMatched { sequence }
        } else {
            CommandOutcome::ReadbackMismatch { sequence }
        };
        let point = self
            .points
            .get_mut(point_id)
            .ok_or(CommandReject::UnknownPoint)?;
        point.sequence = sequence;
        point.observed_value = Some(value);
        point.quality = CommandQuality::Good;
        Ok(())
    }

    pub fn outcome(&self, command_id: &str) -> Option<&CommandRecord> {
        self.records.get(command_id)
    }

    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

fn is_terminal(outcome: &CommandOutcome) -> bool {
    matches!(
        outcome,
        CommandOutcome::DeviceNack
            | CommandOutcome::ReadbackMatched { .. }
            | CommandOutcome::ReadbackMismatch { .. }
            | CommandOutcome::Expired
            | CommandOutcome::TimedOut
            | CommandOutcome::RejectedBeforeDispatch(_)
    )
}

fn valid_id(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn engine() -> CommandEngine {
        let mut engine = CommandEngine::new(7, 3, 2).unwrap();
        engine
            .install_lease(AccessLease {
                owner_id: "operator".into(),
                expires_at_monotonic_ns: 10_000,
                allowed_points: ["ahu.supply_fan.enable".to_string()].into_iter().collect(),
            })
            .unwrap();
        engine
            .register_point(
                "ahu.supply_fan.enable".into(),
                CommandPointState {
                    generation: 7,
                    sequence: 11,
                    observed_value: Some(json!(false)),
                    quality: CommandQuality::Good,
                    writable: true,
                    interlock_permitted: true,
                    winning_priority: None,
                    winning_owner: None,
                },
            )
            .unwrap();
        engine
    }

    fn request(id: &str) -> CommandRequest {
        CommandRequest {
            command_id: id.into(),
            idempotency_key: format!("idem-{id}"),
            point_id: "ahu.supply_fan.enable".into(),
            owner_id: "operator".into(),
            value: json!(true),
            priority: 8,
            generation: 7,
            epoch: 3,
            expected_point_sequence: 11,
            deadline_monotonic_ns: 9_000,
        }
    }

    #[test]
    fn only_current_owner_can_relinquish_point_priority() {
        let mut engine = engine();
        engine.submit(request("cmd-1"), 100).unwrap();
        assert_eq!(
            engine.relinquish_point("intruder", "ahu.supply_fan.enable", 7, 3, 101),
            Err(CommandReject::MissingLease)
        );
        assert_eq!(
            engine.relinquish_point("operator", "ahu.supply_fan.enable", 7, 3, 101),
            Err(CommandReject::OwnershipBusy)
        );
        engine.take_next_for_dispatch(101).unwrap();
        engine
            .record_device_acknowledgement("cmd-1", DeviceAcknowledgement::Nack)
            .unwrap();
        assert_eq!(
            engine.relinquish_point("operator", "ahu.supply_fan.enable", 7, 3, 102),
            Ok(())
        );
        let point = engine.points.get("ahu.supply_fan.enable").unwrap();
        assert_eq!(point.winning_owner, None);
        assert_eq!(point.winning_priority, None);
    }

    #[test]
    fn relinquish_rejects_stale_generation_and_epoch() {
        let mut engine = engine();
        engine.submit(request("cmd-1"), 100).unwrap();
        assert!(matches!(
            engine.relinquish_point("operator", "ahu.supply_fan.enable", 6, 3, 101),
            Err(CommandReject::StaleGeneration { .. })
        ));
        assert_eq!(
            engine.relinquish_point("operator", "ahu.supply_fan.enable", 7, 2, 101),
            Err(CommandReject::InvalidEpoch)
        );
    }

    #[test]
    fn admits_command_only_with_valid_lease_and_point_state() {
        let mut engine = engine();
        assert_eq!(engine.submit(request("cmd-1"), 100), Ok(()));
        assert_eq!(engine.queue_len(), 1);
    }

    #[test]
    fn rejects_expired_lease_before_queueing() {
        let mut engine = engine();
        let mut command = request("cmd-1");
        command.deadline_monotonic_ns = 9_500;
        engine
            .leases
            .get_mut("operator")
            .unwrap()
            .expires_at_monotonic_ns = 9_000;
        assert_eq!(
            engine.submit(command, 9_100),
            Err(CommandReject::LeaseExpired)
        );
    }

    #[test]
    fn rejects_stale_generation() {
        let mut engine = engine();
        let mut command = request("cmd-1");
        command.generation = 6;
        assert!(matches!(
            engine.submit(command, 100),
            Err(CommandReject::StaleGeneration { .. })
        ));
    }

    #[test]
    fn rejects_uncertain_or_bad_quality() {
        let mut engine = engine();
        engine
            .points
            .get_mut("ahu.supply_fan.enable")
            .unwrap()
            .quality = CommandQuality::Uncertain;
        assert_eq!(
            engine.submit(request("cmd-1"), 100),
            Err(CommandReject::PointQualityNotGood)
        );
    }

    #[test]
    fn rejects_interlock_denial() {
        let mut engine = engine();
        engine
            .points
            .get_mut("ahu.supply_fan.enable")
            .unwrap()
            .interlock_permitted = false;
        assert_eq!(
            engine.submit(request("cmd-1"), 100),
            Err(CommandReject::InterlockDenied)
        );
    }

    #[test]
    fn rejects_priority_outside_niagara_bacnet_range() {
        let mut engine = engine();
        let mut command = request("cmd-1");
        command.priority = 0;
        assert_eq!(
            engine.submit(command, 100),
            Err(CommandReject::InvalidPriority)
        );
        let mut command = request("cmd-2");
        command.priority = 17;
        assert_eq!(
            engine.submit(command, 100),
            Err(CommandReject::InvalidPriority)
        );
    }

    #[test]
    fn rejects_lower_priority_owner() {
        let mut engine = engine();
        let point = engine.points.get_mut("ahu.supply_fan.enable").unwrap();
        point.winning_priority = Some(4);
        point.winning_owner = Some("safety".into());
        assert_eq!(
            engine.submit(request("cmd-1"), 100),
            Err(CommandReject::PriorityLost)
        );
    }

    fn fill_command_history(engine: &mut CommandEngine, terminal_first: bool) {
        for index in 0..MAX_TRACKED_COMMANDS {
            let id = format!("history-{index}");
            let outcome = if index == 0 && terminal_first {
                CommandOutcome::DeviceNack
            } else {
                CommandOutcome::Dispatched
            };
            let command = request(&id);
            engine
                .idempotency
                .insert(command.idempotency_key.clone(), id.clone());
            engine.records.insert(
                id.clone(),
                CommandRecord {
                    request: command,
                    outcome,
                    device_acknowledgement: None,
                    readback_value: None,
                },
            );
            engine.record_order.push_back(id);
        }
    }

    #[test]
    fn terminal_history_is_evicted_with_its_idempotency_key() {
        let mut engine = engine();
        fill_command_history(&mut engine, true);
        assert_eq!(engine.records.len(), MAX_TRACKED_COMMANDS);
        assert_eq!(engine.submit(request("fresh-command"), 100), Ok(()));
        assert!(!engine.records.contains_key("history-0"));
        assert!(!engine.idempotency.contains_key("idem-history-0"));
        assert!(engine.records.contains_key("history-1"));
        assert_eq!(engine.records.len(), MAX_TRACKED_COMMANDS);
    }

    #[test]
    fn history_saturation_never_evicts_active_commands() {
        let mut engine = engine();
        fill_command_history(&mut engine, false);
        assert_eq!(
            engine.submit(request("fresh-command"), 100),
            Err(CommandReject::QueueFull)
        );
        assert_eq!(engine.records.len(), MAX_TRACKED_COMMANDS);
        assert!(engine.records.contains_key("history-0"));
        assert!(engine.idempotency.contains_key("idem-history-0"));
    }

    #[test]
    fn bounded_queue_rejects_overflow() {
        let mut engine = engine();
        assert_eq!(engine.submit(request("cmd-1"), 100), Ok(()));
        assert_eq!(engine.submit(request("cmd-2"), 100), Ok(()));
        assert_eq!(
            engine.submit(request("cmd-3"), 100),
            Err(CommandReject::QueueFull)
        );
    }

    #[test]
    fn idempotency_key_cannot_be_reused() {
        let mut engine = engine();
        assert_eq!(engine.submit(request("cmd-1"), 100), Ok(()));
        let mut duplicate = request("cmd-2");
        duplicate.idempotency_key = "idem-cmd-1".into();
        assert_eq!(
            engine.submit(duplicate, 100),
            Err(CommandReject::DuplicateIdempotencyKey)
        );
    }

    #[test]
    fn revoked_lease_is_rechecked_before_dispatch() {
        let mut engine = engine();
        engine.submit(request("cmd-1"), 100).unwrap();
        assert!(engine.revoke_lease("operator"));
        assert!(engine.take_next_for_dispatch(101).is_none());
        assert_eq!(
            engine.outcome("cmd-1").unwrap().outcome,
            CommandOutcome::RejectedBeforeDispatch(CommandReject::LeaseExpired)
        );
    }

    #[test]
    fn point_quality_is_rechecked_before_dispatch() {
        let mut engine = engine();
        engine.submit(request("cmd-1"), 100).unwrap();
        engine
            .points
            .get_mut("ahu.supply_fan.enable")
            .unwrap()
            .quality = CommandQuality::CommLost;
        assert!(engine.take_next_for_dispatch(101).is_none());
        assert_eq!(
            engine.outcome("cmd-1").unwrap().outcome,
            CommandOutcome::RejectedBeforeDispatch(CommandReject::PointQualityNotGood)
        );
    }

    #[test]
    fn in_flight_timeout_rejects_late_ack_and_readback() {
        let mut engine = engine();
        engine.submit(request("cmd-timeout"), 100).unwrap();
        engine.take_next_for_dispatch(101).unwrap();
        assert_eq!(
            engine.expire_inflight("cmd-timeout", 8_999),
            Err(CommandReject::InvalidDeadline)
        );
        engine.expire_inflight("cmd-timeout", 9_000).unwrap();
        assert_eq!(
            engine.record_device_acknowledgement("cmd-timeout", DeviceAcknowledgement::Ack),
            Err(CommandReject::InvalidTransition)
        );
        assert_eq!(
            engine.record_readback("cmd-timeout", "ahu.supply_fan.enable", 7, json!(true), 12),
            Err(CommandReject::InvalidTransition)
        );
        assert_eq!(
            engine.outcome("cmd-timeout").unwrap().outcome,
            CommandOutcome::TimedOut
        );
    }

    #[test]
    fn device_ack_is_not_physical_readback() {
        let mut engine = engine();
        engine.submit(request("cmd-1"), 100).unwrap();
        engine.take_next_for_dispatch(101).unwrap();
        engine
            .record_device_acknowledgement("cmd-1", DeviceAcknowledgement::Ack)
            .unwrap();
        assert_eq!(
            engine.outcome("cmd-1").unwrap().outcome,
            CommandOutcome::DeviceAck
        );
        assert!(engine.outcome("cmd-1").unwrap().readback_value.is_none());
    }

    #[test]
    fn readback_is_separate_and_must_follow_ack() {
        let mut engine = engine();
        engine.submit(request("cmd-1"), 100).unwrap();
        engine.take_next_for_dispatch(101).unwrap();
        assert_eq!(
            engine.record_readback("cmd-1", "ahu.supply_fan.enable", 7, json!(true), 12),
            Err(CommandReject::InvalidTransition)
        );
        engine
            .record_device_acknowledgement("cmd-1", DeviceAcknowledgement::Ack)
            .unwrap();
        engine
            .record_readback("cmd-1", "ahu.supply_fan.enable", 7, json!(true), 12)
            .unwrap();
        assert_eq!(
            engine.outcome("cmd-1").unwrap().outcome,
            CommandOutcome::ReadbackMatched { sequence: 12 }
        );
        let point = engine.points.get("ahu.supply_fan.enable").unwrap();
        assert_eq!(point.sequence, 12);
        assert_eq!(point.observed_value, Some(json!(true)));
        assert_eq!(point.quality, CommandQuality::Good);
    }

    #[test]
    fn higher_priority_command_fences_older_queued_command() {
        let mut engine = engine();
        let mut low = request("cmd-low");
        low.priority = 9;
        engine.submit(low, 100).unwrap();
        let mut high = request("cmd-high");
        high.priority = 8;
        engine.submit(high, 100).unwrap();
        let next = engine.take_next_for_dispatch(101).unwrap();
        assert_eq!(next.request.command_id, "cmd-high");
        assert_eq!(
            engine.outcome("cmd-low").unwrap().outcome,
            CommandOutcome::RejectedBeforeDispatch(CommandReject::PriorityLost)
        );
    }

    #[test]
    fn late_device_ack_is_fenced_after_generation_activation() {
        let mut engine = engine();
        engine.submit(request("cmd-1"), 100).unwrap();
        engine.take_next_for_dispatch(101).unwrap();
        engine.activate_generation(8, 4).unwrap();
        assert_eq!(
            engine.record_device_acknowledgement("cmd-1", DeviceAcknowledgement::Ack),
            Err(CommandReject::StaleGeneration {
                expected: 8,
                received: 7,
            })
        );
    }

    #[test]
    fn generation_activation_marks_queued_commands_rejected() {
        let mut engine = engine();
        engine.submit(request("cmd-1"), 100).unwrap();
        engine.activate_generation(8, 4).unwrap();
        assert_eq!(
            engine.outcome("cmd-1").unwrap().outcome,
            CommandOutcome::RejectedBeforeDispatch(CommandReject::StaleGeneration {
                expected: 8,
                received: 7,
            })
        );
    }

    #[test]
    fn generation_activation_clears_leases_points_and_pending_commands() {
        let mut engine = engine();
        engine.submit(request("cmd-1"), 100).unwrap();
        engine.activate_generation(8, 4).unwrap();
        assert_eq!(engine.generation(), 8);
        assert_eq!(engine.queue_len(), 0);
        assert!(engine.take_next_for_dispatch(101).is_none());
    }
}

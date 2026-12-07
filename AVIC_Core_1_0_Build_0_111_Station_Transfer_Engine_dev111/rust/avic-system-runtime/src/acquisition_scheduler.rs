//! Station-owned, protocol-neutral cyclic acquisition scheduler.
//!
//! This module plans bounded read work. It does not perform I/O, own Worker
//! processes, or route telemetry. The Station Runtime dispatches returned jobs
//! through its authenticated, bounded Worker acquisition lane. The Rust
//! Supervisor owns Worker lifecycle and endpoint admission, but is not a
//! telemetry or acquisition hot-path proxy. Results are accepted only through
//! the authenticated Station Runtime Data Plane.
//!
//! One in-flight request per Worker preserves the sequential avic.driver.ipc
//! contract and prevents a slow serial device from creating an unbounded queue.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub const MAX_ACQUISITION_TASKS: usize = 65_536;
pub const MAX_POINTS_PER_TASK: usize = 4_096;
pub const MAX_JOBS_PER_POLL: usize = 1_024;
pub const MAX_DOMAIN_CONCURRENCY: usize = 256;
pub const MIN_ACQUISITION_INTERVAL: Duration = Duration::from_millis(50);
pub const MAX_ACQUISITION_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
pub const MIN_ACQUISITION_TIMEOUT: Duration = Duration::from_millis(10);
pub const MAX_ACQUISITION_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquisitionTransport {
    BacnetIp,
    BacnetMstp,
    ModbusTcp,
    ModbusRtu,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionOperation {
    ModbusRead {
        unit_id: u8,
        function: u8,
        address: u16,
        count: u16,
    },
    BacnetReadProperty {
        device_instance: u32,
        object_type: u16,
        object_instance: u32,
        property_id: u32,
        array_index: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquisitionPollingClass {
    Fast,
    Normal,
    Slow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcquisitionTask {
    /// Physical/logical port scheduling domain. Tasks sharing a domain obey
    /// one bounded concurrency budget even when they belong to different Workers.
    pub scheduling_domain_id: String,
    /// Engineering tuning class; interval remains the resolved effective period.
    pub polling_class: AcquisitionPollingClass,
    pub task_id: String,
    pub worker_id: String,
    pub driver_instance_id: String,
    /// Epoch and session are issued by the active Station binding for this Worker.
    pub worker_epoch: u64,
    pub worker_session_id: String,
    pub transport: AcquisitionTransport,
    /// Canonical Station Point IDs covered by this read operation.
    pub point_ids: Vec<String>,
    pub operation: AcquisitionOperation,
    pub interval: Duration,
    pub timeout: Duration,
    pub first_deadline: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquisitionSchedulerError {
    InvalidStationIdentity,
    InvalidGeneration,
    InvalidWorkerEpoch,
    InvalidWorkerSession,
    WorkerSessionMismatch,
    WorkerNotRegistered,
    WorkerStillInFlight,
    WorkerEpochNotAdvanced,
    WorkerSessionReused,
    InvalidTaskId,
    InvalidWorkerId,
    InvalidDriverInstanceId,
    InvalidSchedulingDomain,
    InvalidDomainConcurrency,
    DomainConcurrencyBelowInFlight,
    InvalidPointBindings,
    DuplicatePointBinding,
    InvalidInterval,
    InvalidTimeout,
    OperationTransportMismatch,
    InvalidModbusRead,
    InvalidBacnetRead,
    TaskCapacityReached,
    DuplicateTask,
    UnknownTask,
    TaskInFlight,
    DispatchSequenceOverflow,
    InvalidPollBudget,
    StaleCompletion,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcquisitionJob {
    pub station_id: String,
    pub generation: u64,
    pub epoch: u64,
    pub task_id: String,
    pub worker_id: String,
    pub driver_instance_id: String,
    pub scheduling_domain_id: String,
    pub polling_class: AcquisitionPollingClass,
    pub worker_session_id: String,
    pub transport: AcquisitionTransport,
    pub point_ids: Vec<String>,
    pub operation: AcquisitionOperation,
    pub dispatch_sequence: u64,
    pub timeout: Duration,
    pub deadline: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpiredAcquisition {
    pub task_id: String,
    pub worker_id: String,
    pub dispatch_sequence: u64,
    pub point_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AcquisitionSchedulerStats {
    pub dispatched: u64,
    pub expired: u64,
    pub skipped_periods: u64,
    pub busy_worker_skips: u64,
    pub busy_domain_skips: u64,
    pub fast_dispatched: u64,
    pub normal_dispatched: u64,
    pub slow_dispatched: u64,
    pub blocked_worker_skips: u64,
}

#[derive(Clone, Debug)]
struct InFlight {
    sequence: u64,
    deadline: Instant,
}

#[derive(Clone, Debug)]
struct ScheduledTask {
    descriptor: AcquisitionTask,
    next_deadline: Instant,
    next_sequence: u64,
    in_flight: Option<InFlight>,
}

#[derive(Clone, Debug)]
pub struct AcquisitionScheduler {
    station_id: String,
    generation: u64,
    tasks: BTreeMap<String, ScheduledTask>,
    worker_in_flight: BTreeMap<String, String>,
    domain_in_flight: BTreeMap<String, usize>,
    domain_limits: BTreeMap<String, usize>,
    /// A timed-out Worker may still own the physical bus until its process is
    /// replaced. Keep that port slot reserved until a newer session is fenced in.
    quarantined_worker_domains: BTreeMap<String, String>,
    blocked_workers: BTreeSet<String>,
    round_robin_cursor: usize,
    stats: AcquisitionSchedulerStats,
}

fn valid_identifier(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

impl AcquisitionTask {
    pub fn validate(&self) -> Result<(), AcquisitionSchedulerError> {
        if !valid_identifier(&self.task_id) {
            return Err(AcquisitionSchedulerError::InvalidTaskId);
        }
        if !valid_identifier(&self.worker_id) {
            return Err(AcquisitionSchedulerError::InvalidWorkerId);
        }
        if !valid_identifier(&self.driver_instance_id) {
            return Err(AcquisitionSchedulerError::InvalidDriverInstanceId);
        }
        if !valid_identifier(&self.scheduling_domain_id) {
            return Err(AcquisitionSchedulerError::InvalidSchedulingDomain);
        }
        if self.worker_epoch == 0 {
            return Err(AcquisitionSchedulerError::InvalidWorkerEpoch);
        }
        if !valid_identifier(&self.worker_session_id) {
            return Err(AcquisitionSchedulerError::InvalidWorkerSession);
        }
        if self.point_ids.is_empty() || self.point_ids.len() > MAX_POINTS_PER_TASK {
            return Err(AcquisitionSchedulerError::InvalidPointBindings);
        }
        let mut points = BTreeSet::new();
        for point_id in &self.point_ids {
            if !valid_identifier(point_id) {
                return Err(AcquisitionSchedulerError::InvalidPointBindings);
            }
            if !points.insert(point_id) {
                return Err(AcquisitionSchedulerError::DuplicatePointBinding);
            }
        }
        if self.interval < MIN_ACQUISITION_INTERVAL || self.interval > MAX_ACQUISITION_INTERVAL {
            return Err(AcquisitionSchedulerError::InvalidInterval);
        }
        if self.timeout < MIN_ACQUISITION_TIMEOUT
            || self.timeout > MAX_ACQUISITION_TIMEOUT
            || self.timeout > self.interval
        {
            return Err(AcquisitionSchedulerError::InvalidTimeout);
        }
        match (&self.transport, &self.operation) {
            (
                AcquisitionTransport::ModbusTcp | AcquisitionTransport::ModbusRtu,
                AcquisitionOperation::ModbusRead {
                    unit_id,
                    function,
                    address,
                    count,
                },
            ) => {
                if !(1..=247).contains(unit_id)
                    || !(1..=4).contains(function)
                    || *count == 0
                    || (*function <= 2 && *count > 2_000)
                    || (*function >= 3 && *count > 125)
                    || u32::from(*address) + u32::from(*count) > 65_536
                {
                    return Err(AcquisitionSchedulerError::InvalidModbusRead);
                }
            }
            (
                AcquisitionTransport::BacnetIp | AcquisitionTransport::BacnetMstp,
                AcquisitionOperation::BacnetReadProperty {
                    device_instance,
                    object_type,
                    object_instance,
                    property_id: _,
                    array_index: _,
                },
            ) => {
                if *device_instance > 4_194_303
                    || *object_type > 1_023
                    || *object_instance > 4_194_303
                {
                    return Err(AcquisitionSchedulerError::InvalidBacnetRead);
                }
            }
            _ => return Err(AcquisitionSchedulerError::OperationTransportMismatch),
        }
        Ok(())
    }
}

impl AcquisitionScheduler {
    pub fn new(
        station_id: impl Into<String>,
        generation: u64,
    ) -> Result<Self, AcquisitionSchedulerError> {
        let station_id = station_id.into();
        if !valid_identifier(&station_id) {
            return Err(AcquisitionSchedulerError::InvalidStationIdentity);
        }
        if generation == 0 {
            return Err(AcquisitionSchedulerError::InvalidGeneration);
        }
        Ok(Self {
            station_id,
            generation,
            tasks: BTreeMap::new(),
            worker_in_flight: BTreeMap::new(),
            domain_in_flight: BTreeMap::new(),
            domain_limits: BTreeMap::new(),
            quarantined_worker_domains: BTreeMap::new(),
            blocked_workers: BTreeSet::new(),
            round_robin_cursor: 0,
            stats: AcquisitionSchedulerStats::default(),
        })
    }

    /// Configure a bounded concurrency budget for one physical/logical port.
    /// Unconfigured domains default to one in-flight operation.
    pub fn set_domain_concurrency(
        &mut self,
        domain_id: &str,
        max_in_flight: usize,
    ) -> Result<(), AcquisitionSchedulerError> {
        if !valid_identifier(domain_id) {
            return Err(AcquisitionSchedulerError::InvalidSchedulingDomain);
        }
        if max_in_flight == 0 || max_in_flight > MAX_DOMAIN_CONCURRENCY {
            return Err(AcquisitionSchedulerError::InvalidDomainConcurrency);
        }
        if self.domain_in_flight.get(domain_id).copied().unwrap_or(0) > max_in_flight {
            return Err(AcquisitionSchedulerError::DomainConcurrencyBelowInFlight);
        }
        self.domain_limits.insert(domain_id.to_owned(), max_in_flight);
        Ok(())
    }

    pub fn register(&mut self, task: AcquisitionTask) -> Result<(), AcquisitionSchedulerError> {
        task.validate()?;
        if self.tasks.contains_key(&task.task_id) {
            return Err(AcquisitionSchedulerError::DuplicateTask);
        }
        if self.tasks.len() >= MAX_ACQUISITION_TASKS {
            return Err(AcquisitionSchedulerError::TaskCapacityReached);
        }
        if self.tasks.values().any(|existing| {
            existing.descriptor.worker_id == task.worker_id
                && (existing.descriptor.worker_epoch != task.worker_epoch
                    || existing.descriptor.worker_session_id != task.worker_session_id)
        }) {
            return Err(AcquisitionSchedulerError::WorkerSessionMismatch);
        }
        let new_points: BTreeSet<&str> = task.point_ids.iter().map(String::as_str).collect();
        if self.tasks.values().any(|existing| {
            existing
                .descriptor
                .point_ids
                .iter()
                .any(|point| new_points.contains(point.as_str()))
        }) {
            return Err(AcquisitionSchedulerError::DuplicatePointBinding);
        }
        let task_id = task.task_id.clone();
        let first_deadline = task.first_deadline;
        self.tasks.insert(
            task_id,
            ScheduledTask {
                descriptor: task,
                next_deadline: first_deadline,
                next_sequence: 1,
                in_flight: None,
            },
        );
        Ok(())
    }

    pub fn remove(&mut self, task_id: &str) -> Result<(), AcquisitionSchedulerError> {
        let task = self
            .tasks
            .get(task_id)
            .ok_or(AcquisitionSchedulerError::UnknownTask)?;
        if task.in_flight.is_some() {
            return Err(AcquisitionSchedulerError::TaskInFlight);
        }
        let worker_id = task.descriptor.worker_id.clone();
        self.tasks.remove(task_id);
        if self.worker_in_flight.get(&worker_id).map(String::as_str) == Some(task_id) {
            self.worker_in_flight.remove(&worker_id);
        }
        Ok(())
    }

    /// Dispatch due jobs fairly. A late task is coalesced to its next future
    /// deadline; missed scans are counted, never replayed as a catch-up burst.
    /// A Worker already executing a request is skipped without queueing work.
    pub fn poll(
        &mut self,
        now: Instant,
        max_jobs: usize,
    ) -> Result<Vec<AcquisitionJob>, AcquisitionSchedulerError> {
        if max_jobs == 0 || max_jobs > MAX_JOBS_PER_POLL {
            return Err(AcquisitionSchedulerError::InvalidPollBudget);
        }
        if self.tasks.is_empty() {
            return Ok(Vec::new());
        }

        let task_ids: Vec<String> = self.tasks.keys().cloned().collect();
        let len = task_ids.len();
        let start = self.round_robin_cursor % len;
        let mut jobs = Vec::with_capacity(max_jobs.min(len));
        let mut inspected = 0usize;

        while inspected < len && jobs.len() < max_jobs {
            let index = (start + inspected) % len;
            inspected += 1;
            let task_id = &task_ids[index];

            let Some(task) = self.tasks.get_mut(task_id) else {
                continue;
            };
            if self.blocked_workers.contains(&task.descriptor.worker_id) {
                if now >= task.next_deadline {
                    self.stats.blocked_worker_skips =
                        self.stats.blocked_worker_skips.saturating_add(1);
                }
                continue;
            }
            if now < task.next_deadline {
                continue;
            }

            let late = now.duration_since(task.next_deadline);
            let skipped_u128 = late.as_nanos() / task.descriptor.interval.as_nanos();
            let skipped = u64::try_from(skipped_u128)
                .map_err(|_| AcquisitionSchedulerError::InvalidInterval)?;
            let periods = skipped
                .checked_add(1)
                .ok_or(AcquisitionSchedulerError::InvalidInterval)?;
            let periods_u32 =
                u32::try_from(periods).map_err(|_| AcquisitionSchedulerError::InvalidInterval)?;
            let advance = task
                .descriptor
                .interval
                .checked_mul(periods_u32)
                .ok_or(AcquisitionSchedulerError::InvalidInterval)?;
            task.next_deadline = task
                .next_deadline
                .checked_add(advance)
                .ok_or(AcquisitionSchedulerError::InvalidInterval)?;
            self.stats.skipped_periods = self.stats.skipped_periods.saturating_add(skipped);

            if task.in_flight.is_some()
                || self
                    .worker_in_flight
                    .contains_key(&task.descriptor.worker_id)
            {
                self.stats.busy_worker_skips = self.stats.busy_worker_skips.saturating_add(1);
                continue;
            }
            let domain_id = task.descriptor.scheduling_domain_id.clone();
            let domain_in_flight = self
                .domain_in_flight
                .get(&domain_id)
                .copied()
                .unwrap_or(0);
            let domain_limit = self.domain_limits.get(&domain_id).copied().unwrap_or(1);
            if domain_in_flight >= domain_limit {
                self.stats.busy_domain_skips = self.stats.busy_domain_skips.saturating_add(1);
                continue;
            }

            let sequence = task.next_sequence;
            task.next_sequence = task
                .next_sequence
                .checked_add(1)
                .ok_or(AcquisitionSchedulerError::DispatchSequenceOverflow)?;
            let deadline = now
                .checked_add(task.descriptor.timeout)
                .ok_or(AcquisitionSchedulerError::InvalidTimeout)?;
            task.in_flight = Some(InFlight { sequence, deadline });
            self.worker_in_flight
                .insert(task.descriptor.worker_id.clone(), task_id.clone());
            self.domain_in_flight
                .insert(domain_id.clone(), domain_in_flight + 1);
            match task.descriptor.polling_class {
                AcquisitionPollingClass::Fast => {
                    self.stats.fast_dispatched = self.stats.fast_dispatched.saturating_add(1);
                }
                AcquisitionPollingClass::Normal => {
                    self.stats.normal_dispatched = self.stats.normal_dispatched.saturating_add(1);
                }
                AcquisitionPollingClass::Slow => {
                    self.stats.slow_dispatched = self.stats.slow_dispatched.saturating_add(1);
                }
            }
            jobs.push(AcquisitionJob {
                station_id: self.station_id.clone(),
                generation: self.generation,
                epoch: task.descriptor.worker_epoch,
                task_id: task_id.clone(),
                worker_id: task.descriptor.worker_id.clone(),
                driver_instance_id: task.descriptor.driver_instance_id.clone(),
                scheduling_domain_id: domain_id,
                polling_class: task.descriptor.polling_class,
                worker_session_id: task.descriptor.worker_session_id.clone(),
                transport: task.descriptor.transport,
                point_ids: task.descriptor.point_ids.clone(),
                operation: task.descriptor.operation.clone(),
                dispatch_sequence: sequence,
                timeout: task.descriptor.timeout,
                deadline,
            });
            self.stats.dispatched = self.stats.dispatched.saturating_add(1);
        }

        self.round_robin_cursor = (start + 1) % len;
        Ok(jobs)
    }

    /// Expire timed-out reads and quarantine their Worker. A timeout does not
    /// prove that the old process stopped executing; only a newer authenticated
    /// Worker session may release the quarantine.
    pub fn expire_overdue(&mut self, now: Instant) -> Vec<ExpiredAcquisition> {
        let expired_ids: Vec<String> = self
            .tasks
            .iter()
            .filter_map(|(task_id, task)| {
                task.in_flight
                    .as_ref()
                    .filter(|flight| now >= flight.deadline)
                    .map(|_| task_id.clone())
            })
            .collect();
        let mut expired = Vec::with_capacity(expired_ids.len());
        for task_id in expired_ids {
            if let Some(task) = self.tasks.get_mut(&task_id) {
                if let Some(flight) = task.in_flight.take() {
                    let worker_id = task.descriptor.worker_id.clone();
                    if self.worker_in_flight.get(&worker_id).map(String::as_str)
                        == Some(task_id.as_str())
                    {
                        self.worker_in_flight.remove(&worker_id);
                    }
                    let domain_id = task.descriptor.scheduling_domain_id.clone();
                    // Do not release this port's in-flight slot on timeout. The
                    // old process may still be executing or holding a serial bus.
                    // Only authenticated replacement of that Worker session
                    // proves the old process generation has been fenced out.
                    self.quarantined_worker_domains
                        .insert(worker_id.clone(), domain_id);
                    self.blocked_workers.insert(worker_id.clone());
                    expired.push(ExpiredAcquisition {
                        task_id,
                        worker_id,
                        dispatch_sequence: flight.sequence,
                        point_ids: task.descriptor.point_ids.clone(),
                    });
                    self.stats.expired = self.stats.expired.saturating_add(1);
                }
            }
        }
        expired
    }

    pub fn complete(
        &mut self,
        task_id: &str,
        dispatch_sequence: u64,
    ) -> Result<(), AcquisitionSchedulerError> {
        let task = self
            .tasks
            .get_mut(task_id)
            .ok_or(AcquisitionSchedulerError::UnknownTask)?;
        let flight = task
            .in_flight
            .as_ref()
            .ok_or(AcquisitionSchedulerError::StaleCompletion)?;
        if flight.sequence != dispatch_sequence {
            return Err(AcquisitionSchedulerError::StaleCompletion);
        }
        let worker_id = task.descriptor.worker_id.clone();
        let domain_id = task.descriptor.scheduling_domain_id.clone();
        task.in_flight = None;
        if self.worker_in_flight.get(&worker_id).map(String::as_str) == Some(task_id) {
            self.worker_in_flight.remove(&worker_id);
        }
        self.release_domain_slot(&domain_id);
        Ok(())
    }

    /// Install a newly authenticated Worker process session after restart.
    /// A timed-out Worker remains blocked until both Epoch and Session ID advance.
    pub fn replace_worker_session(
        &mut self,
        worker_id: &str,
        new_epoch: u64,
        new_session_id: &str,
    ) -> Result<(), AcquisitionSchedulerError> {
        if !valid_identifier(worker_id) {
            return Err(AcquisitionSchedulerError::InvalidWorkerId);
        }
        if new_epoch == 0 {
            return Err(AcquisitionSchedulerError::InvalidWorkerEpoch);
        }
        if !valid_identifier(new_session_id) {
            return Err(AcquisitionSchedulerError::InvalidWorkerSession);
        }
        if self.worker_in_flight.contains_key(worker_id) {
            return Err(AcquisitionSchedulerError::WorkerStillInFlight);
        }
        let mut found = false;
        let mut previous_epoch = 0u64;
        let mut previous_session = None;
        for task in self.tasks.values() {
            if task.descriptor.worker_id == worker_id {
                found = true;
                previous_epoch = previous_epoch.max(task.descriptor.worker_epoch);
                previous_session = Some(task.descriptor.worker_session_id.as_str());
            }
        }
        if !found {
            return Err(AcquisitionSchedulerError::WorkerNotRegistered);
        }
        if new_epoch <= previous_epoch {
            return Err(AcquisitionSchedulerError::WorkerEpochNotAdvanced);
        }
        if previous_session == Some(new_session_id)
            || self
                .tasks
                .values()
                .any(|task| task.descriptor.worker_session_id.as_str() == new_session_id)
        {
            return Err(AcquisitionSchedulerError::WorkerSessionReused);
        }
        for task in self.tasks.values_mut() {
            if task.descriptor.worker_id == worker_id {
                task.descriptor.worker_epoch = new_epoch;
                task.descriptor.worker_session_id = new_session_id.to_owned();
            }
        }
        if let Some(domain_id) = self.quarantined_worker_domains.remove(worker_id) {
            self.release_domain_slot(&domain_id);
        }
        self.blocked_workers.remove(worker_id);
        Ok(())
    }

    fn release_domain_slot(&mut self, domain_id: &str) {
        let remove_domain = if let Some(count) = self.domain_in_flight.get_mut(domain_id) {
            *count = count.saturating_sub(1);
            *count == 0
        } else {
            false
        };
        if remove_domain {
            self.domain_in_flight.remove(domain_id);
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.tasks.values().map(|task| task.next_deadline).min()
    }

    pub fn stats(&self) -> &AcquisitionSchedulerStats {
        &self.stats
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modbus_task(
        task_id: &str,
        worker_id: &str,
        first_deadline: Instant,
        interval: Duration,
    ) -> AcquisitionTask {
        AcquisitionTask {
            task_id: task_id.into(),
            worker_id: worker_id.into(),
            driver_instance_id: format!("driver-{worker_id}"),
            scheduling_domain_id: format!("port-{worker_id}"),
            polling_class: AcquisitionPollingClass::Normal,
            worker_epoch: 11,
            worker_session_id: format!("session-{worker_id}"),
            transport: AcquisitionTransport::ModbusTcp,
            point_ids: vec![format!("point-{task_id}")],
            operation: AcquisitionOperation::ModbusRead {
                unit_id: 1,
                function: 3,
                address: 0,
                count: 1,
            },
            interval,
            timeout: Duration::from_millis(500).min(interval),
            first_deadline,
        }
    }

    #[test]
    fn dispatches_only_due_work_and_carries_station_fences() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 7).unwrap();
        scheduler
            .register(modbus_task(
                "task-1",
                "worker-1",
                now,
                Duration::from_secs(1),
            ))
            .unwrap();
        assert!(scheduler
            .poll(now - Duration::from_millis(1), 8)
            .unwrap()
            .is_empty());
        let jobs = scheduler.poll(now, 8).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].generation, 7);
        assert_eq!(jobs[0].epoch, 11);
        assert_eq!(jobs[0].worker_session_id, "session-worker-1");
        assert_eq!(jobs[0].dispatch_sequence, 1);
    }

    #[test]
    fn enforces_one_in_flight_job_per_worker_and_resumes_after_completion() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 1).unwrap();
        scheduler
            .register(modbus_task(
                "a",
                "shared-worker",
                now,
                Duration::from_millis(100),
            ))
            .unwrap();
        scheduler
            .register(modbus_task(
                "b",
                "shared-worker",
                now,
                Duration::from_millis(100),
            ))
            .unwrap();
        let first = scheduler.poll(now, 8).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(scheduler.stats().busy_worker_skips, 1);
        scheduler
            .complete(&first[0].task_id, first[0].dispatch_sequence)
            .unwrap();
        let next = scheduler.poll(now + Duration::from_millis(100), 8).unwrap();
        assert_eq!(next.len(), 1);
        assert_ne!(first[0].task_id, next[0].task_id);
    }

    #[test]
    fn enforces_per_domain_concurrency_while_independent_domains_run_in_parallel() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 1).unwrap();
        let mut first = modbus_task("a", "worker-a", now, Duration::from_millis(100));
        first.scheduling_domain_id = "serial-bus-1".into();
        let mut second = modbus_task("b", "worker-b", now, Duration::from_millis(100));
        second.scheduling_domain_id = "serial-bus-1".into();
        let mut independent = modbus_task("c", "worker-c", now, Duration::from_millis(100));
        independent.scheduling_domain_id = "ethernet-port-2".into();
        scheduler.register(first).unwrap();
        scheduler.register(second).unwrap();
        scheduler.register(independent).unwrap();

        let jobs = scheduler.poll(now, 8).unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(jobs.iter().any(|job| job.task_id == "a"));
        assert!(jobs.iter().any(|job| job.task_id == "c"));
        assert_eq!(scheduler.stats().busy_domain_skips, 1);
    }

    #[test]
    fn domain_concurrency_is_explicitly_configurable_and_bounded() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 1).unwrap();
        assert_eq!(
            scheduler.set_domain_concurrency("serial-bus-1", 0),
            Err(AcquisitionSchedulerError::InvalidDomainConcurrency)
        );
        scheduler.set_domain_concurrency("serial-bus-1", 2).unwrap();

        let mut first = modbus_task("a", "worker-a", now, Duration::from_millis(100));
        first.scheduling_domain_id = "serial-bus-1".into();
        let mut second = modbus_task("b", "worker-b", now, Duration::from_millis(100));
        second.scheduling_domain_id = "serial-bus-1".into();
        scheduler.register(first).unwrap();
        scheduler.register(second).unwrap();

        let jobs = scheduler.poll(now, 8).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(scheduler.stats().normal_dispatched, 2);
    }

    #[test]
    fn timed_out_worker_keeps_physical_domain_reserved_until_new_session() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 1).unwrap();
        let mut timed_out = modbus_task("a", "worker-a", now, Duration::from_secs(10));
        timed_out.scheduling_domain_id = "shared-serial-bus".into();
        timed_out.timeout = Duration::from_millis(500);
        let mut waiting = modbus_task(
            "b",
            "worker-b",
            now + Duration::from_millis(50),
            Duration::from_millis(100),
        );
        waiting.scheduling_domain_id = "shared-serial-bus".into();
        waiting.timeout = Duration::from_millis(50);
        scheduler.register(timed_out).unwrap();
        scheduler.register(waiting).unwrap();

        let first = scheduler.poll(now, 8).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].task_id, "a");

        let expired = scheduler.expire_overdue(now + Duration::from_millis(500));
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].worker_id, "worker-a");

        let blocked = scheduler
            .poll(now + Duration::from_millis(600), 8)
            .unwrap();
        assert!(blocked.is_empty());
        assert_eq!(scheduler.stats().busy_domain_skips, 1);

        scheduler
            .replace_worker_session("worker-a", 12, "session-worker-a-restarted")
            .unwrap();
        let released = scheduler
            .poll(now + Duration::from_millis(700), 8)
            .unwrap();
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].task_id, "b");
    }

    #[test]
    fn coalesces_missed_periods_instead_of_catch_up_burst() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 1).unwrap();
        scheduler
            .register(modbus_task(
                "a",
                "worker-a",
                now,
                Duration::from_millis(100),
            ))
            .unwrap();
        let jobs = scheduler.poll(now + Duration::from_millis(550), 8).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(scheduler.stats().skipped_periods, 5);
        assert!(scheduler.next_deadline().unwrap() > now + Duration::from_millis(550));
    }

    #[test]
    fn expires_timed_out_request_and_rejects_late_completion() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 1).unwrap();
        let mut task = modbus_task("a", "worker-a", now, Duration::from_secs(1));
        task.timeout = Duration::from_millis(100);
        scheduler.register(task).unwrap();
        let job = scheduler.poll(now, 1).unwrap().remove(0);
        let expired = scheduler.expire_overdue(now + Duration::from_millis(100));
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].dispatch_sequence, job.dispatch_sequence);
        assert_eq!(
            scheduler.complete("a", job.dispatch_sequence),
            Err(AcquisitionSchedulerError::StaleCompletion)
        );
    }

    #[test]
    fn timed_out_worker_stays_blocked_until_new_epoch_and_session_are_installed() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 1).unwrap();
        let task = modbus_task("a", "worker-a", now, Duration::from_secs(1));
        scheduler.register(task).unwrap();
        let old_job = scheduler.poll(now, 1).unwrap().remove(0);

        let expired = scheduler.expire_overdue(now + Duration::from_millis(500));
        assert_eq!(expired.len(), 1);
        assert_eq!(
            scheduler
                .poll(now + Duration::from_secs(1), 1)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(scheduler.stats().blocked_worker_skips, 1);
        assert_eq!(
            scheduler.complete("a", old_job.dispatch_sequence),
            Err(AcquisitionSchedulerError::StaleCompletion)
        );

        scheduler
            .replace_worker_session("worker-a", 12, "session-worker-a-restarted")
            .unwrap();
        let restarted = scheduler
            .poll(now + Duration::from_secs(1), 1)
            .unwrap()
            .remove(0);
        assert_eq!(restarted.epoch, 12);
        assert_eq!(restarted.worker_session_id, "session-worker-a-restarted");
        assert_eq!(restarted.dispatch_sequence, 2);
    }

    #[test]
    fn rejects_mixed_worker_sessions_across_tasks() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 1).unwrap();
        scheduler
            .register(modbus_task("a", "worker-a", now, Duration::from_secs(1)))
            .unwrap();
        let mut other = modbus_task("b", "worker-a", now, Duration::from_secs(1));
        other.worker_epoch = 12;
        other.worker_session_id = "different-session".into();
        assert_eq!(
            scheduler.register(other),
            Err(AcquisitionSchedulerError::WorkerSessionMismatch)
        );
    }

    #[test]
    fn rejects_invalid_transport_operation_and_modbus_ranges() {
        let now = Instant::now();
        let mut task = modbus_task("a", "worker-a", now, Duration::from_secs(1));
        task.transport = AcquisitionTransport::BacnetIp;
        assert_eq!(
            task.validate(),
            Err(AcquisitionSchedulerError::OperationTransportMismatch)
        );
        let mut task = modbus_task("b", "worker-b", now, Duration::from_secs(1));
        task.operation = AcquisitionOperation::ModbusRead {
            unit_id: 1,
            function: 3,
            address: 65_535,
            count: 2,
        };
        assert_eq!(
            task.validate(),
            Err(AcquisitionSchedulerError::InvalidModbusRead)
        );
    }

    #[test]
    fn validates_bacnet_read_property_for_ip_and_mstp_transports() {
        let now = Instant::now();
        let mut task = modbus_task("bacnet-ip", "bacnet-worker", now, Duration::from_secs(1));
        task.transport = AcquisitionTransport::BacnetIp;
        task.operation = AcquisitionOperation::BacnetReadProperty {
            device_instance: 4_194_303,
            object_type: 8,
            object_instance: 4_194_303,
            property_id: 85,
            array_index: None,
        };
        assert_eq!(task.validate(), Ok(()));

        task.transport = AcquisitionTransport::BacnetMstp;
        assert_eq!(task.validate(), Ok(()));

        task.operation = AcquisitionOperation::BacnetReadProperty {
            device_instance: 4_194_304,
            object_type: 8,
            object_instance: 1,
            property_id: 85,
            array_index: None,
        };
        assert_eq!(
            task.validate(),
            Err(AcquisitionSchedulerError::InvalidBacnetRead)
        );
    }

    #[test]
    fn rejects_missing_worker_epoch_and_invalid_worker_session() {
        let now = Instant::now();
        let mut task = modbus_task("a", "worker-a", now, Duration::from_secs(1));
        task.worker_epoch = 0;
        assert_eq!(
            task.validate(),
            Err(AcquisitionSchedulerError::InvalidWorkerEpoch)
        );
        task.worker_epoch = 1;
        task.worker_session_id.clear();
        assert_eq!(
            task.validate(),
            Err(AcquisitionSchedulerError::InvalidWorkerSession)
        );
    }

    #[test]
    fn rejects_point_reuse_across_distinct_scheduled_tasks() {
        let now = Instant::now();
        let mut scheduler = AcquisitionScheduler::new("station-1", 1).unwrap();
        scheduler
            .register(modbus_task("a", "worker-a", now, Duration::from_secs(1)))
            .unwrap();
        let mut duplicate = modbus_task("b", "worker-b", now, Duration::from_secs(1));
        duplicate.point_ids = vec!["point-a".into()];
        assert_eq!(
            scheduler.register(duplicate),
            Err(AcquisitionSchedulerError::DuplicatePointBinding)
        );
    }

    #[test]
    fn rejects_duplicate_point_bindings_and_timeout_larger_than_interval() {
        let now = Instant::now();
        let mut task = modbus_task("a", "worker-a", now, Duration::from_millis(100));
        task.point_ids = vec!["same".into(), "same".into()];
        assert_eq!(
            task.validate(),
            Err(AcquisitionSchedulerError::DuplicatePointBinding)
        );
        task.point_ids = vec!["point-a".into()];
        task.timeout = Duration::from_millis(101);
        assert_eq!(
            task.validate(),
            Err(AcquisitionSchedulerError::InvalidTimeout)
        );
    }
}

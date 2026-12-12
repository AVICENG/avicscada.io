//! Rust-owned worker lifecycle and generation fencing.
//! OS process creation, IPC transport and platform identity are subsequent
//! adapters; this crate defines the state machine they must obey.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkerId(String);

impl WorkerId {
    pub fn new(value: impl Into<String>) -> Result<Self, SupervisorError> {
        let value = value.into();
        if value.is_empty() || value.len() > 128 {
            return Err(SupervisorError::InvalidWorkerId);
        }
        Ok(Self(value))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerState {
    Stopped,
    Starting,
    Ready,
    Stopping,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerSnapshot {
    pub worker_id: WorkerId,
    pub state: WorkerState,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisorError {
    InvalidWorkerId,
    UnknownWorker,
    InvalidTransition,
    StaleGeneration,
}

#[derive(Default)]
pub struct Supervisor {
    workers: BTreeMap<WorkerId, WorkerSnapshot>,
}

impl Supervisor {
    pub fn register(&mut self, worker_id: WorkerId) -> Result<(), SupervisorError> {
        if self.workers.contains_key(&worker_id) {
            return Err(SupervisorError::InvalidTransition);
        }
        self.workers.insert(worker_id.clone(), WorkerSnapshot {
            worker_id, state: WorkerState::Stopped, generation: 0,
        });
        Ok(())
    }

    pub fn prepare(&mut self, id: &WorkerId) -> Result<u64, SupervisorError> {
        let worker = self.workers.get_mut(id).ok_or(SupervisorError::UnknownWorker)?;
        if !matches!(worker.state, WorkerState::Stopped | WorkerState::Failed) {
            return Err(SupervisorError::InvalidTransition);
        }
        worker.generation = worker.generation.saturating_add(1);
        worker.state = WorkerState::Starting;
        Ok(worker.generation)
    }

    pub fn mark_ready(&mut self, id: &WorkerId, generation: u64) -> Result<(), SupervisorError> {
        let worker = self.workers.get_mut(id).ok_or(SupervisorError::UnknownWorker)?;
        if worker.generation != generation { return Err(SupervisorError::StaleGeneration); }
        if worker.state != WorkerState::Starting { return Err(SupervisorError::InvalidTransition); }
        worker.state = WorkerState::Ready;
        Ok(())
    }

    pub fn begin_stop(&mut self, id: &WorkerId, generation: u64) -> Result<(), SupervisorError> {
        let worker = self.workers.get_mut(id).ok_or(SupervisorError::UnknownWorker)?;
        if worker.generation != generation { return Err(SupervisorError::StaleGeneration); }
        if worker.state != WorkerState::Ready { return Err(SupervisorError::InvalidTransition); }
        worker.state = WorkerState::Stopping;
        Ok(())
    }

    pub fn confirm_stopped(&mut self, id: &WorkerId, generation: u64) -> Result<(), SupervisorError> {
        let worker = self.workers.get_mut(id).ok_or(SupervisorError::UnknownWorker)?;
        if worker.generation != generation { return Err(SupervisorError::StaleGeneration); }
        if worker.state != WorkerState::Stopping { return Err(SupervisorError::InvalidTransition); }
        worker.state = WorkerState::Stopped;
        Ok(())
    }

    pub fn snapshot(&self, id: &WorkerId) -> Option<&WorkerSnapshot> {
        self.workers.get(id)
    }

    pub fn accepts_generation(&self, id: &WorkerId, generation: u64) -> bool {
        self.workers.get(id).is_some_and(|worker|
            worker.state == WorkerState::Ready && worker.generation == generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_is_explicit_and_fenced() {
        let id = WorkerId::new("bacnet-ip").unwrap();
        let mut supervisor = Supervisor::default();
        supervisor.register(id.clone()).unwrap();
        let generation = supervisor.prepare(&id).unwrap();
        assert_eq!(supervisor.mark_ready(&id, generation + 1), Err(SupervisorError::StaleGeneration));
        supervisor.mark_ready(&id, generation).unwrap();
        assert!(supervisor.accepts_generation(&id, generation));
        supervisor.begin_stop(&id, generation).unwrap();
        supervisor.confirm_stopped(&id, generation).unwrap();
        assert!(!supervisor.accepts_generation(&id, generation));
    }
}

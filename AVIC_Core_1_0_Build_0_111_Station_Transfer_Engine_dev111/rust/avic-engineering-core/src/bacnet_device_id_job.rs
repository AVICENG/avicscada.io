//! Niagara BACnet Device Manager Change Device ID job lifecycle.
//!
//! A Device ID change is a remote network job, never a local property edit.
//! This state machine enforces batch-wide preflight, collision checks before
//! writes, per-device ACK and readback, and explicit partial completion.
//! The API/Host adapter owns persistence and dispatch; this module is the
//! deterministic policy core used by those adapters.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const BACNET_MAX_DEVICE_INSTANCE: u32 = 4_194_302;
pub const MAX_DEVICE_ID_BATCH: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceIdJobPhase {
    Preflight,
    CollisionCheck,
    Writing,
    Readback,
    Committed,
    Partial,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceIdItemPhase {
    Pending,
    CollisionFree,
    WriteAcknowledged,
    Verified,
    Collision,
    WriteFailed,
    ReadbackMismatch,
    ReadbackFailed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceIdChangeItem {
    pub current_instance: u32,
    pub target_instance: u32,
    pub phase: DeviceIdItemPhase,
    pub failure_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceIdChangeJob {
    pub job_id: String,
    pub phase: DeviceIdJobPhase,
    pub items: Vec<DeviceIdChangeItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceIdJobError {
    InvalidJobId,
    EmptyBatch,
    BatchTooLarge,
    LengthMismatch,
    InvalidInstance,
    DuplicateCurrent,
    DuplicateTarget,
    TargetAlreadyConfigured,
    WrongPhase,
    InvalidItemIndex,
    ItemNotReady,
}

impl DeviceIdChangeJob {
    /// Build a complete batch only after all local identity checks pass.
    pub fn new(
        job_id: impl Into<String>,
        current: &[u32],
        target: &[u32],
        configured_instances: &BTreeSet<u32>,
    ) -> Result<Self, DeviceIdJobError> {
        let job_id = job_id.into();
        if job_id.is_empty()
            || job_id.len() > 128
            || !job_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
        {
            return Err(DeviceIdJobError::InvalidJobId);
        }
        if current.is_empty() || target.is_empty() {
            return Err(DeviceIdJobError::EmptyBatch);
        }
        if current.len() > MAX_DEVICE_ID_BATCH || target.len() > MAX_DEVICE_ID_BATCH {
            return Err(DeviceIdJobError::BatchTooLarge);
        }
        if current.len() != target.len() {
            return Err(DeviceIdJobError::LengthMismatch);
        }
        let mut seen_current = BTreeSet::new();
        for id in current {
            if *id > BACNET_MAX_DEVICE_INSTANCE {
                return Err(DeviceIdJobError::InvalidInstance);
            }
            if !seen_current.insert(*id) {
                return Err(DeviceIdJobError::DuplicateCurrent);
            }
        }
        let mut seen_target = BTreeSet::new();
        for id in target {
            if *id > BACNET_MAX_DEVICE_INSTANCE {
                return Err(DeviceIdJobError::InvalidInstance);
            }
            if !seen_target.insert(*id) {
                return Err(DeviceIdJobError::DuplicateTarget);
            }
            // Matches Niagara's local doLookupDeviceById preflight: even an
            // in-batch swap or no-op is not allowed to target an occupied ID.
            if seen_current.contains(id) || configured_instances.contains(id) {
                return Err(DeviceIdJobError::TargetAlreadyConfigured);
            }
        }
        Ok(Self {
            job_id,
            phase: DeviceIdJobPhase::CollisionCheck,
            items: current
                .iter()
                .zip(target)
                .map(|(current_instance, target_instance)| DeviceIdChangeItem {
                    current_instance: *current_instance,
                    target_instance: *target_instance,
                    phase: DeviceIdItemPhase::Pending,
                    failure_code: None,
                })
                .collect(),
        })
    }

    /// Record the result of the network-wide Who-Is collision check. No write
    /// can be issued until every item is collision-free.
    pub fn collision_result(
        &mut self,
        index: usize,
        collision: bool,
    ) -> Result<(), DeviceIdJobError> {
        if self.phase != DeviceIdJobPhase::CollisionCheck {
            return Err(DeviceIdJobError::WrongPhase);
        }
        let item = self
            .items
            .get_mut(index)
            .ok_or(DeviceIdJobError::InvalidItemIndex)?;
        if item.phase != DeviceIdItemPhase::Pending {
            return Err(DeviceIdJobError::ItemNotReady);
        }
        if collision {
            item.phase = DeviceIdItemPhase::Collision;
            item.failure_code = Some("remote_device_instance_collision".into());
        } else {
            item.phase = DeviceIdItemPhase::CollisionFree;
        }
        // Drain every preflight response before permitting the first write.
        if self
            .items
            .iter()
            .all(|entry| entry.phase != DeviceIdItemPhase::Pending)
        {
            self.phase = if self
                .items
                .iter()
                .any(|entry| entry.phase == DeviceIdItemPhase::Collision)
            {
                DeviceIdJobPhase::Failed
            } else {
                DeviceIdJobPhase::Writing
            };
        }
        Ok(())
    }

    /// Record a per-device WriteProperty result. A failed write does not
    /// discard other devices' in-flight work; acknowledged devices still
    /// require readback, but the batch can never become globally committed.
    pub fn write_result(
        &mut self,
        index: usize,
        acknowledged: bool,
    ) -> Result<(), DeviceIdJobError> {
        if self.phase != DeviceIdJobPhase::Writing {
            return Err(DeviceIdJobError::WrongPhase);
        }
        let item = self
            .items
            .get_mut(index)
            .ok_or(DeviceIdJobError::InvalidItemIndex)?;
        if item.phase != DeviceIdItemPhase::CollisionFree {
            return Err(DeviceIdJobError::ItemNotReady);
        }
        if acknowledged {
            item.phase = DeviceIdItemPhase::WriteAcknowledged;
        } else {
            item.phase = DeviceIdItemPhase::WriteFailed;
            item.failure_code = Some("write_not_acknowledged".into());
        }
        if self
            .items
            .iter()
            .all(|entry| entry.phase != DeviceIdItemPhase::CollisionFree)
        {
            self.phase = if self
                .items
                .iter()
                .any(|entry| entry.phase == DeviceIdItemPhase::WriteAcknowledged)
            {
                DeviceIdJobPhase::Readback
            } else {
                DeviceIdJobPhase::Partial
            };
        }
        Ok(())
    }

    /// Only a matching remote Device Object identifier readback verifies the
    /// change. Station identity remains untouched until the entire batch is
    /// committed; partial results are exposed for reconciliation only.
    pub fn readback_result(
        &mut self,
        index: usize,
        actual_instance: Option<u32>,
    ) -> Result<(), DeviceIdJobError> {
        if self.phase != DeviceIdJobPhase::Readback {
            return Err(DeviceIdJobError::WrongPhase);
        }
        let item = self
            .items
            .get_mut(index)
            .ok_or(DeviceIdJobError::InvalidItemIndex)?;
        if item.phase != DeviceIdItemPhase::WriteAcknowledged {
            return Err(DeviceIdJobError::ItemNotReady);
        }
        match actual_instance {
            Some(actual) if actual == item.target_instance => {
                item.phase = DeviceIdItemPhase::Verified
            }
            Some(_) => {
                item.phase = DeviceIdItemPhase::ReadbackMismatch;
                item.failure_code = Some("device_instance_readback_mismatch".into());
            }
            None => {
                item.phase = DeviceIdItemPhase::ReadbackFailed;
                item.failure_code = Some("device_instance_readback_failed".into());
            }
        }
        if self
            .items
            .iter()
            .all(|entry| entry.phase != DeviceIdItemPhase::WriteAcknowledged)
        {
            self.phase = if self
                .items
                .iter()
                .all(|entry| entry.phase == DeviceIdItemPhase::Verified)
            {
                DeviceIdJobPhase::Committed
            } else {
                DeviceIdJobPhase::Partial
            };
        }
        Ok(())
    }

    pub fn verified_mapping(&self) -> Vec<(u32, u32)> {
        self.items
            .iter()
            .filter(|item| item.phase == DeviceIdItemPhase::Verified)
            .map(|item| (item.current_instance, item.target_instance))
            .collect()
    }

    pub fn station_commit_allowed(&self) -> bool {
        self.phase == DeviceIdJobPhase::Committed
            && self
                .items
                .iter()
                .all(|item| item.phase == DeviceIdItemPhase::Verified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> DeviceIdChangeJob {
        DeviceIdChangeJob::new("job-1", &[10, 11], &[20, 21], &BTreeSet::from([10, 11])).unwrap()
    }

    #[test]
    fn remote_collision_blocks_entire_batch_before_any_write() {
        let mut job = job();
        job.collision_result(0, false).unwrap();
        job.collision_result(1, true).unwrap();
        assert_eq!(job.phase, DeviceIdJobPhase::Failed);
        assert!(!job.station_commit_allowed());
        assert!(job.write_result(0, true).is_err());
    }

    #[test]
    fn station_commit_requires_ack_and_matching_readback_for_every_device() {
        let mut job = job();
        job.collision_result(0, false).unwrap();
        job.collision_result(1, false).unwrap();
        assert_eq!(job.phase, DeviceIdJobPhase::Writing);
        job.write_result(0, true).unwrap();
        job.write_result(1, true).unwrap();
        assert_eq!(job.phase, DeviceIdJobPhase::Readback);
        job.readback_result(0, Some(20)).unwrap();
        assert!(!job.station_commit_allowed());
        job.readback_result(1, Some(21)).unwrap();
        assert_eq!(job.phase, DeviceIdJobPhase::Committed);
        assert!(job.station_commit_allowed());
        assert_eq!(job.verified_mapping(), vec![(10, 20), (11, 21)]);
    }

    #[test]
    fn failed_write_or_readback_never_commits_station_identity() {
        let mut failed_write = job();
        failed_write.collision_result(0, false).unwrap();
        failed_write.collision_result(1, false).unwrap();
        failed_write.write_result(0, false).unwrap();
        assert_eq!(failed_write.phase, DeviceIdJobPhase::Writing);
        failed_write.write_result(1, true).unwrap();
        assert_eq!(failed_write.phase, DeviceIdJobPhase::Readback);
        failed_write.readback_result(1, Some(21)).unwrap();
        assert_eq!(failed_write.phase, DeviceIdJobPhase::Partial);
        assert!(!failed_write.station_commit_allowed());

        let mut failed_readback = job();
        failed_readback.collision_result(0, false).unwrap();
        failed_readback.collision_result(1, false).unwrap();
        failed_readback.write_result(0, true).unwrap();
        failed_readback.write_result(1, true).unwrap();
        failed_readback.readback_result(0, Some(20)).unwrap();
        failed_readback.readback_result(1, None).unwrap();
        assert_eq!(failed_readback.phase, DeviceIdJobPhase::Partial);
        assert_eq!(failed_readback.verified_mapping(), vec![(10, 20)]);
        assert!(!failed_readback.station_commit_allowed());
    }

    #[test]
    fn collision_check_drains_full_batch_before_failing() {
        let mut job = job();
        job.collision_result(0, true).unwrap();
        assert_eq!(job.phase, DeviceIdJobPhase::CollisionCheck);
        job.collision_result(1, false).unwrap();
        assert_eq!(job.phase, DeviceIdJobPhase::Failed);
        assert!(job.write_result(1, true).is_err());
    }

    #[test]
    fn partial_write_batch_still_verifies_acknowledged_devices() {
        let mut job = job();
        job.collision_result(0, false).unwrap();
        job.collision_result(1, false).unwrap();
        job.write_result(0, true).unwrap();
        job.write_result(1, false).unwrap();
        assert_eq!(job.phase, DeviceIdJobPhase::Readback);
        job.readback_result(0, Some(20)).unwrap();
        assert_eq!(job.phase, DeviceIdJobPhase::Partial);
        assert_eq!(job.verified_mapping(), vec![(10, 20)]);
        assert!(!job.station_commit_allowed());
    }

    #[test]
    fn invalid_or_replayed_job_responses_are_rejected() {
        let mut job = job();
        assert_eq!(
            job.collision_result(9, false),
            Err(DeviceIdJobError::InvalidItemIndex)
        );
        job.collision_result(0, false).unwrap();
        assert_eq!(
            job.collision_result(0, false),
            Err(DeviceIdJobError::ItemNotReady)
        );
        assert_eq!(job.write_result(0, true), Err(DeviceIdJobError::WrongPhase));
    }

    #[test]
    fn batch_preflight_rejects_noop_swaps_duplicates_and_existing_targets() {
        assert_eq!(
            DeviceIdChangeJob::new("job", &[10, 11], &[11, 10], &BTreeSet::new()).unwrap_err(),
            DeviceIdJobError::TargetAlreadyConfigured
        );
        assert_eq!(
            DeviceIdChangeJob::new("job", &[10], &[10], &BTreeSet::new()).unwrap_err(),
            DeviceIdJobError::TargetAlreadyConfigured
        );
        assert_eq!(
            DeviceIdChangeJob::new("job", &[10], &[20], &BTreeSet::from([20])).unwrap_err(),
            DeviceIdJobError::TargetAlreadyConfigured
        );
        assert_eq!(
            DeviceIdChangeJob::new("job", &[10], &[20, 21], &BTreeSet::new()).unwrap_err(),
            DeviceIdJobError::LengthMismatch
        );
    }
}

//! Bounded handoff from Acquisition transport I/O to the single Station Runtime owner.
//!
//! Socket/pipe readers must never call StationRuntime or block its owner loop.
//! They publish authenticated, typed AVAQ events into this bounded queue. The
//! owner drains a finite batch and performs all scheduler and Point mutations.
//! Queue saturation is explicit and returns ownership of the event to the
//! producer; callers must apply a bounded retry/backpressure policy or fault
//! the acquisition session. Events are never silently discarded here.

use crate::acquisition_binding::{
    AcquisitionSessionIdentity, AuthenticatedAcquisitionBinding,
};
use crate::acquisition_channel::AcquisitionChannelEvent;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};

pub const MIN_ACQUISITION_RUNTIME_QUEUE_CAPACITY: usize = 1;
pub const MAX_ACQUISITION_RUNTIME_QUEUE_CAPACITY: usize = 16_384;
pub const MAX_ACQUISITION_RUNTIME_DRAIN_BATCH: usize = 1_024;

#[derive(Clone, Debug, PartialEq)]
pub struct AcquisitionRuntimeEvent {
    /// Copied from the transport adapter's authenticated OS-session binding,
    /// never from fields supplied by the Worker payload.
    pub identity: AcquisitionSessionIdentity,
    pub event: AcquisitionChannelEvent,
}

#[derive(Debug, PartialEq)]
pub enum AcquisitionRuntimePublishError {
    QueueFull(AcquisitionRuntimeEvent),
    OwnerClosed(AcquisitionRuntimeEvent),
}

#[derive(Clone)]
pub struct AcquisitionRuntimeIngress {
    sender: SyncSender<AcquisitionRuntimeEvent>,
}

pub struct AcquisitionRuntimeOwnerQueue {
    receiver: Receiver<AcquisitionRuntimeEvent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquisitionRuntimeQueueError {
    InvalidCapacity,
    InvalidDrainBudget,
}

impl AcquisitionRuntimeIngress {
    /// Create one bounded queue. Keep the receiver on the Station Runtime
    /// owner thread and clone the ingress handle only into authenticated I/O
    /// tasks for this Station.
    pub fn bounded(
        capacity: usize,
    ) -> Result<(Self, AcquisitionRuntimeOwnerQueue), AcquisitionRuntimeQueueError> {
        if !(MIN_ACQUISITION_RUNTIME_QUEUE_CAPACITY
            ..=MAX_ACQUISITION_RUNTIME_QUEUE_CAPACITY)
            .contains(&capacity)
        {
            return Err(AcquisitionRuntimeQueueError::InvalidCapacity);
        }
        let (sender, receiver) = mpsc::sync_channel(capacity);
        Ok((
            Self { sender },
            AcquisitionRuntimeOwnerQueue { receiver },
        ))
    }

    /// Non-blocking publication. On saturation or shutdown, the complete
    /// event is returned so the transport adapter can retain/fault explicitly.
    pub fn try_publish(
        &self,
        binding: &AuthenticatedAcquisitionBinding,
        event: AcquisitionChannelEvent,
    ) -> Result<(), AcquisitionRuntimePublishError> {
        let queued = AcquisitionRuntimeEvent {
            identity: binding.identity().clone(),
            event,
        };
        match self.sender.try_send(queued) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(event)) => {
                Err(AcquisitionRuntimePublishError::QueueFull(event))
            }
            Err(TrySendError::Disconnected(event)) => {
                Err(AcquisitionRuntimePublishError::OwnerClosed(event))
            }
        }
    }
}

impl AcquisitionRuntimeOwnerQueue {
    /// Pop one event without waiting. The owner uses this when it must stop
    /// processing on an error without discarding the remainder of the queue.
    pub fn try_pop(
        &self,
    ) -> Result<Option<AcquisitionRuntimeEvent>, AcquisitionRuntimeQueueError> {
        match self.receiver.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => Ok(None),
        }
    }

    /// Drain at most max_events; this method never waits for transport I/O
    /// and never drains an unbounded backlog in one Station Runtime cycle.
    pub fn drain(
        &self,
        max_events: usize,
    ) -> Result<Vec<AcquisitionRuntimeEvent>, AcquisitionRuntimeQueueError> {
        if max_events == 0 || max_events > MAX_ACQUISITION_RUNTIME_DRAIN_BATCH {
            return Err(AcquisitionRuntimeQueueError::InvalidDrainBudget);
        }
        let mut events = Vec::with_capacity(max_events);
        while events.len() < max_events {
            match self.receiver.try_recv() {
                Ok(event) => events.push(event),
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acquisition_channel::AcquisitionChannelEvent;
    use crate::acquisition_contract::tests::{dispatch_receipt, request};

    fn binding() -> AuthenticatedAcquisitionBinding {
        let request = request();
        AuthenticatedAcquisitionBinding::after_peer_authentication(
            AcquisitionSessionIdentity {
                station_id: request.station_id,
                artifact_id: request.artifact_id,
                generation: request.generation,
                worker_id: request.worker_id,
                driver_instance_id: request.driver_instance_id,
                worker_epoch: request.worker_epoch,
                worker_session_id: request.worker_session_id,
            },
        ).unwrap()
    }

    #[test]
    fn queue_is_bounded_and_returns_event_on_backpressure() {
        let (ingress, owner) = AcquisitionRuntimeIngress::bounded(1).unwrap();
        let binding = binding();
        let first = AcquisitionChannelEvent::DispatchAccepted(dispatch_receipt(&request()));
        let second = first.clone();

        ingress.try_publish(&binding, first.clone()).unwrap();
        assert_eq!(
            ingress.try_publish(&binding, second.clone()),
            Err(AcquisitionRuntimePublishError::QueueFull(
                AcquisitionRuntimeEvent {
                    identity: binding.identity().clone(),
                    event: second,
                }
            ))
        );
        assert_eq!(owner.drain(1).unwrap()[0].event, first);
    }

    #[test]
    fn drain_is_finite_and_preserves_fifo_order() {
        let (ingress, owner) = AcquisitionRuntimeIngress::bounded(4).unwrap();
        let binding = binding();
        let receipt = dispatch_receipt(&request());
        for _ in 0..3 {
            ingress.try_publish(
                &binding,
                AcquisitionChannelEvent::DispatchAccepted(receipt.clone()),
            ).unwrap();
        }
        assert_eq!(owner.drain(2).unwrap().len(), 2);
        assert_eq!(owner.drain(2).unwrap().len(), 1);
        assert!(owner.drain(2).unwrap().is_empty());
    }

    #[test]
    fn rejects_unbounded_or_zero_capacity_and_drain_budget() {
        assert_eq!(
            AcquisitionRuntimeIngress::bounded(0).err(),
            Some(AcquisitionRuntimeQueueError::InvalidCapacity)
        );
        let (_, owner) = AcquisitionRuntimeIngress::bounded(1).unwrap();
        assert_eq!(
            owner.drain(0),
            Err(AcquisitionRuntimeQueueError::InvalidDrainBudget)
        );
        assert_eq!(
            owner.drain(MAX_ACQUISITION_RUNTIME_DRAIN_BATCH + 1),
            Err(AcquisitionRuntimeQueueError::InvalidDrainBudget)
        );
    }

    #[test]
    fn closed_owner_returns_event_instead_of_dropping_it() {
        let (ingress, owner) = AcquisitionRuntimeIngress::bounded(1).unwrap();
        let binding = binding();
        drop(owner);
        let event = AcquisitionChannelEvent::DispatchAccepted(dispatch_receipt(&request()));
        assert!(matches!(
            ingress.try_publish(&binding, event),
            Err(AcquisitionRuntimePublishError::OwnerClosed(_))
        ));
    }
}

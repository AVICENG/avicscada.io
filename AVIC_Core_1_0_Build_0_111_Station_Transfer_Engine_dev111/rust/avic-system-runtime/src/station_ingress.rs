//! Bounded, loss-explicit telemetry ingress for the Rust Station Runtime.
//!
//! This is a single-source/local queue primitive only. It MUST NOT multiplex
//! multiple Driver Workers. Multi-Worker telemetry must use worker_ingress::WorkerIngressHub,
//! which provides independent per-Worker lanes and fair scheduling.
//!
//! This queue accepts PointValue telemetry only. Physical commands, ownership
//! changes and other non-lossy control events have no API in this module and
//! must use their separately versioned, non-lossy command/control path.
//!
//! The queue is single-owner (&mut self), bounded by both item count and
//! accounted payload bytes, and uses reject-newest overflow semantics. It
//! never silently evicts an already accepted sample.

use crate::station_runtime::{PointPublishError, PointValue, StationRuntime};
use std::collections::VecDeque;

const POINT_ENVELOPE_OVERHEAD_BYTES: usize = 96;
const MAX_INGRESS_ITEMS: usize = 65_536;
const MAX_INGRESS_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointIngressLimits {
    pub max_items: usize,
    pub max_bytes: usize,
}

impl PointIngressLimits {
    pub fn validate(self) -> Result<Self, PointIngressError> {
        if self.max_items == 0
            || self.max_bytes == 0
            || self.max_items > MAX_INGRESS_ITEMS
            || self.max_bytes > MAX_INGRESS_BYTES
        {
            return Err(PointIngressError::InvalidLimits);
        }
        Ok(self)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointIngressItem {
    pub point_id: String,
    pub point: PointValue,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointIngressStats {
    pub accepted: u64,
    pub dequeued: u64,
    pub rejected_full: u64,
    pub rejected_oversize: u64,
    pub rejected_publish: u64,
    pub queued_items: usize,
    pub queued_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointIngressError {
    InvalidLimits,
    InvalidPointId,
    PayloadTooLarge {
        accounted_bytes: usize,
        max_bytes: usize,
    },
    Full {
        queued_items: usize,
        queued_bytes: usize,
    },
    PublishRejected(PointPublishError),
}

#[derive(Debug)]
struct QueuedPoint {
    item: PointIngressItem,
    accounted_bytes: usize,
}

/// Bounded telemetry-only queue. The owner must drain it and pass items to
/// StationRuntime::publish_point, which remains authoritative for lifecycle,
/// generation, schema and sequence validation.
#[derive(Debug)]
pub struct PointIngress {
    limits: PointIngressLimits,
    queue: VecDeque<QueuedPoint>,
    stats: PointIngressStats,
}

impl PointIngress {
    pub fn new(limits: PointIngressLimits) -> Result<Self, PointIngressError> {
        let limits = limits.validate()?;
        Ok(Self {
            limits,
            queue: VecDeque::new(),
            stats: PointIngressStats::default(),
        })
    }

    /// Enqueue one telemetry sample. Overflow rejects the newest sample;
    /// previously accepted samples are never overwritten.
    pub fn try_push(
        &mut self,
        point_id: impl Into<String>,
        point: PointValue,
    ) -> Result<(), PointIngressError> {
        let point_id = point_id.into();
        if point_id.trim().is_empty() {
            return Err(PointIngressError::InvalidPointId);
        }

        let value_bytes = serde_json::to_vec(&point.value)
            .map_err(|_| PointIngressError::PayloadTooLarge {
                accounted_bytes: usize::MAX,
                max_bytes: self.limits.max_bytes,
            })?
            .len();
        let accounted_bytes = POINT_ENVELOPE_OVERHEAD_BYTES
            .checked_add(point_id.len())
            .and_then(|n| n.checked_add(point.source_id.len()))
            .and_then(|n| n.checked_add(value_bytes))
            .unwrap_or(usize::MAX);

        if accounted_bytes > self.limits.max_bytes {
            self.stats.rejected_oversize = self.stats.rejected_oversize.saturating_add(1);
            return Err(PointIngressError::PayloadTooLarge {
                accounted_bytes,
                max_bytes: self.limits.max_bytes,
            });
        }

        if self.queue.len() >= self.limits.max_items
            || self.stats.queued_bytes.saturating_add(accounted_bytes) > self.limits.max_bytes
        {
            self.stats.rejected_full = self.stats.rejected_full.saturating_add(1);
            return Err(PointIngressError::Full {
                queued_items: self.queue.len(),
                queued_bytes: self.stats.queued_bytes,
            });
        }

        self.queue.push_back(QueuedPoint {
            item: PointIngressItem { point_id, point },
            accounted_bytes,
        });
        self.stats.accepted = self.stats.accepted.saturating_add(1);
        self.stats.queued_items = self.queue.len();
        self.stats.queued_bytes = self.stats.queued_bytes.saturating_add(accounted_bytes);
        Ok(())
    }

    /// Legacy unbound queue: it may retain samples for inspection, but it
    /// cannot publish into StationRuntime without a live Control Binding.
    /// The bound Worker path is WorkerIngressHub::enqueue_bound_batch.
    pub fn publish_next(
        &mut self,
        _runtime: &mut StationRuntime,
    ) -> Result<bool, PointIngressError> {
        if self.queue.is_empty() {
            return Ok(false);
        }
        self.stats.rejected_publish = self.stats.rejected_publish.saturating_add(1);
        Err(PointIngressError::PublishRejected(
            PointPublishError::SessionNotAdmitted,
        ))
    }

    /// Explicit removal for a quarantine/rejection workflow after handling.
    pub fn discard_front(&mut self) -> Option<PointIngressItem> {
        self.pop()
    }

    pub fn peek(&self) -> Option<&PointIngressItem> {
        self.queue.front().map(|queued| &queued.item)
    }

    pub fn pop(&mut self) -> Option<PointIngressItem> {
        let queued = self.queue.pop_front()?;
        self.stats.queued_items = self.queue.len();
        self.stats.queued_bytes = self
            .stats
            .queued_bytes
            .saturating_sub(queued.accounted_bytes);
        self.stats.dequeued = self.stats.dequeued.saturating_add(1);
        Some(queued.item)
    }

    pub fn stats(&self) -> PointIngressStats {
        self.stats
    }

    pub fn limits(&self) -> PointIngressLimits {
        self.limits
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::station_runtime::{PointQuality, POINT_VALUE_SCHEMA_VERSION};
    use serde_json::Value;

    fn point(sequence: u64) -> PointValue {
        PointValue {
            value: Value::from(sequence),
            quality: PointQuality::Good,
            source_timestamp_ns: None,
            receive_timestamp_ns: 10,
            server_timestamp_ns: 11,
            source_id: "worker:hvac-01".to_owned(),
            generation: 1,
            sequence,
            status_flags: 0,
            schema_version: POINT_VALUE_SCHEMA_VERSION,
        }
    }

    #[test]
    fn rejects_zero_capacity_or_byte_budget() {
        assert_eq!(
            PointIngress::new(PointIngressLimits {
                max_items: 0,
                max_bytes: 10
            })
            .err(),
            Some(PointIngressError::InvalidLimits)
        );
        assert_eq!(
            PointIngress::new(PointIngressLimits {
                max_items: 1,
                max_bytes: 0
            })
            .err(),
            Some(PointIngressError::InvalidLimits)
        );
    }

    #[test]
    fn rejects_limits_above_hard_safety_ceiling() {
        assert_eq!(
            PointIngress::new(PointIngressLimits {
                max_items: MAX_INGRESS_ITEMS + 1,
                max_bytes: 1024,
            })
            .err(),
            Some(PointIngressError::InvalidLimits)
        );
        assert_eq!(
            PointIngress::new(PointIngressLimits {
                max_items: 1,
                max_bytes: MAX_INGRESS_BYTES + 1,
            })
            .err(),
            Some(PointIngressError::InvalidLimits)
        );
    }

    #[test]
    fn bounded_queue_rejects_newest_without_evicting_accepted_samples() {
        let mut ingress = PointIngress::new(PointIngressLimits {
            max_items: 2,
            max_bytes: 4096,
        })
        .unwrap();

        ingress.try_push("p1", point(1)).unwrap();
        ingress.try_push("p2", point(2)).unwrap();
        assert!(matches!(
            ingress.try_push("p3", point(3)),
            Err(PointIngressError::Full {
                queued_items: 2,
                ..
            })
        ));

        assert_eq!(ingress.pop().unwrap().point.sequence, 1);
        assert_eq!(ingress.pop().unwrap().point.sequence, 2);
        assert!(ingress.pop().is_none());

        let stats = ingress.stats();
        assert_eq!(stats.accepted, 2);
        assert_eq!(stats.dequeued, 2);
        assert_eq!(stats.rejected_full, 1);
        assert_eq!(stats.queued_items, 0);
        assert_eq!(stats.queued_bytes, 0);
    }

    #[test]
    fn byte_budget_is_enforced_even_when_item_capacity_remains() {
        let mut ingress = PointIngress::new(PointIngressLimits {
            max_items: 10,
            max_bytes: 140,
        })
        .unwrap();

        assert!(matches!(
            ingress.try_push("temperature.sensor.with.long.identifier", point(1)),
            Err(PointIngressError::PayloadTooLarge { .. })
        ));
        assert_eq!(ingress.stats().rejected_oversize, 1);
        assert!(ingress.is_empty());
    }

    #[test]
    fn byte_budget_rejects_newest_when_aggregate_queue_would_overflow() {
        let mut ingress = PointIngress::new(PointIngressLimits {
            max_items: 10,
            max_bytes: 220,
        })
        .unwrap();

        ingress.try_push("p1", point(1)).unwrap();
        let first_bytes = ingress.stats().queued_bytes;
        assert!(first_bytes > 0);
        assert!(matches!(
            ingress.try_push("p2", point(2)),
            Err(PointIngressError::Full { .. })
        ));
        assert_eq!(ingress.stats().queued_items, 1);
        assert_eq!(ingress.stats().queued_bytes, first_bytes);
        assert_eq!(ingress.pop().unwrap().point.sequence, 1);
    }

    #[test]
    fn empty_point_identifier_is_rejected() {
        let mut ingress = PointIngress::new(PointIngressLimits {
            max_items: 1,
            max_bytes: 1024,
        })
        .unwrap();
        assert_eq!(
            ingress.try_push("  ", point(1)),
            Err(PointIngressError::InvalidPointId)
        );
    }

    #[test]
    fn unbound_ingress_cannot_publish_into_station_runtime() {
        let mut ingress = PointIngress::new(PointIngressLimits {
            max_items: 2,
            max_bytes: 4096,
        })
        .unwrap();
        ingress.try_push("space.temp", point(1)).unwrap();
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        runtime.start().unwrap();
        assert_eq!(
            ingress.publish_next(&mut runtime),
            Err(PointIngressError::PublishRejected(
                PointPublishError::SessionNotAdmitted
            ))
        );
        assert_eq!(ingress.stats().queued_items, 1);
        assert!(runtime.point_snapshot("space.temp").is_none());
        assert_eq!(ingress.stats().dequeued, 0);
    }

    #[test]
    fn rejected_runtime_publish_keeps_message_queued_for_inspection() {
        let mut ingress = PointIngress::new(PointIngressLimits {
            max_items: 2,
            max_bytes: 4096,
        })
        .unwrap();
        ingress.try_push("space.temp", point(1)).unwrap();
        let mut runtime = StationRuntime::new("station-a", 2).unwrap();
        runtime.start().unwrap();
        assert_eq!(
            ingress.publish_next(&mut runtime),
            Err(PointIngressError::PublishRejected(
                PointPublishError::StaleGeneration {
                    expected: 2,
                    received: 1
                }
            ))
        );
        assert_eq!(ingress.stats().queued_items, 1);
        assert_eq!(ingress.stats().dequeued, 0);
        assert_eq!(ingress.stats().rejected_publish, 1);
        assert_eq!(ingress.peek().unwrap().point.sequence, 1);
        assert!(runtime.point_snapshot("space.temp").is_none());
    }

    #[test]
    fn empty_ingress_delivery_is_a_noop() {
        let mut ingress = PointIngress::new(PointIngressLimits {
            max_items: 1,
            max_bytes: 1024,
        })
        .unwrap();
        let mut runtime = StationRuntime::new("station-a", 1).unwrap();
        runtime.start().unwrap();
        assert_eq!(ingress.publish_next(&mut runtime), Ok(false));
        assert_eq!(ingress.stats().dequeued, 0);
    }

    #[test]
    fn queue_is_fifo_and_can_accept_after_capacity_is_released() {
        let mut ingress = PointIngress::new(PointIngressLimits {
            max_items: 1,
            max_bytes: 1024,
        })
        .unwrap();

        ingress.try_push("p", point(1)).unwrap();
        assert_eq!(ingress.pop().unwrap().point.sequence, 1);
        ingress.try_push("p", point(2)).unwrap();
        assert_eq!(ingress.pop().unwrap().point.sequence, 2);
    }
}

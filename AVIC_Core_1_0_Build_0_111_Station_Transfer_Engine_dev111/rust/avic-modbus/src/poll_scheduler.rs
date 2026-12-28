//! Station-owned port of Niagara BPollScheduler / BBasicPollGroup scheduling.
//!
//! The three rate names are labels, not an enforced ordering of configured
//! intervals. Defaults follow Niagara's common 1s / 5s / 30s rates; callers
//! may configure any positive interval. Newly subscribed pollables enter the
//! LIFO dibs stack and are serviced before the regular rate buckets.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PollRate {
    Fast,
    Normal,
    Slow,
}

impl PollRate {
    pub fn from_tag(tag: &str) -> Result<Self, PollSchedulerError> {
        match tag.trim().to_ascii_lowercase().as_str() {
            "fast" => Ok(Self::Fast),
            "normal" => Ok(Self::Normal),
            "slow" => Ok(Self::Slow),
            _ => Err(PollSchedulerError::UnknownFrequency(tag.to_owned())),
        }
    }

    pub fn fastest(left: Self, right: Self) -> Self {
        left.min(right)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollSchedulerConfig {
    pub enabled: bool,
    pub fast_rate_ms: u64,
    pub normal_rate_ms: u64,
    pub slow_rate_ms: u64,
    pub rebuild_interval_ms: u64,
}

impl Default for PollSchedulerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            fast_rate_ms: 1_000,
            normal_rate_ms: 5_000,
            slow_rate_ms: 30_000,
            rebuild_interval_ms: 10_000,
        }
    }
}

impl PollSchedulerConfig {
    pub fn validate(&self) -> Result<(), PollSchedulerError> {
        if self.fast_rate_ms == 0 || self.normal_rate_ms == 0
            || self.slow_rate_ms == 0 || self.rebuild_interval_ms == 0
        {
            return Err(PollSchedulerError::ZeroInterval);
        }
        Ok(())
    }

    pub fn interval_ms(&self, rate: PollRate) -> u64 {
        match rate {
            PollRate::Fast => self.fast_rate_ms,
            PollRate::Normal => self.normal_rate_ms,
            PollRate::Slow => self.slow_rate_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollSchedulerError {
    UnknownFrequency(String),
    ZeroInterval,
    DuplicatePollable(u64),
    UnknownPollable(u64),
    NoPollInFlight,
    WrongPollCompletion { expected: u64, actual: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScheduledPollable {
    rate: PollRate,
    enabled: bool,
    next_due_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InFlightPoll {
    pollable_id: u64,
    scheduled_due_ms: u64,
    from_dibs: bool,
}

/// One scheduler belongs to one Modbus Network/session domain. It does not
/// perform I/O; it yields exactly one Station pollable for the existing
/// TCP transaction queue or serial half-duplex queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationPollScheduler {
    config: PollSchedulerConfig,
    pollables: BTreeMap<u64, ScheduledPollable>,
    dibs_lifo: Vec<u64>,
    in_flight: Option<InFlightPoll>,
    last_rebuild_ms: Option<u64>,
}

impl StationPollScheduler {
    pub fn new(config: PollSchedulerConfig) -> Result<Self, PollSchedulerError> {
        config.validate()?;
        Ok(Self {
            config,
            pollables: BTreeMap::new(),
            dibs_lifo: Vec::new(),
            in_flight: None,
            last_rebuild_ms: None,
        })
    }

    pub fn config(&self) -> PollSchedulerConfig { self.config }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.config.enabled = enabled;
    }

    /// Mirrors BBasicPollGroup.readSubscribed(): a newly subscribed pollable
    /// is pushed onto the top of the dibs stack and receives first service.
    pub fn subscribe(
        &mut self, pollable_id: u64, rate: PollRate, now_ms: u64,
    ) -> Result<(), PollSchedulerError> {
        if self.pollables.contains_key(&pollable_id) {
            return Err(PollSchedulerError::DuplicatePollable(pollable_id));
        }
        self.pollables.insert(pollable_id, ScheduledPollable {
            rate, enabled: true, next_due_ms: None,
        });
        self.dibs_lifo.push(pollable_id);
        self.last_rebuild_ms.get_or_insert(now_ms);
        Ok(())
    }

    pub fn subscribe_frequency(
        &mut self, pollable_id: u64, frequency_tag: &str, now_ms: u64,
    ) -> Result<(), PollSchedulerError> {
        self.subscribe(pollable_id, PollRate::from_tag(frequency_tag)?, now_ms)
    }

    /// Unsubscription removes the pollable from all scheduler queues. An
    /// in-flight transport operation must still be retired by its session.
    pub fn unsubscribe(&mut self, pollable_id: u64) -> Result<(), PollSchedulerError> {
        if self.pollables.remove(&pollable_id).is_none() {
            return Err(PollSchedulerError::UnknownPollable(pollable_id));
        }
        self.dibs_lifo.retain(|id| *id != pollable_id);
        if self.in_flight.map(|poll| poll.pollable_id) == Some(pollable_id) {
            self.in_flight = None;
        }
        Ok(())
    }

    pub fn set_pollable_enabled(
        &mut self, pollable_id: u64, enabled: bool,
    ) -> Result<(), PollSchedulerError> {
        let pollable = self.pollables.get_mut(&pollable_id)
            .ok_or(PollSchedulerError::UnknownPollable(pollable_id))?;
        pollable.enabled = enabled;
        if enabled && pollable.next_due_ms.is_none() {
            self.last_rebuild_ms = None;
        }
        Ok(())
    }

    pub fn set_frequency(
        &mut self, pollable_id: u64, rate: PollRate,
    ) -> Result<(), PollSchedulerError> {
        let pollable = self.pollables.get_mut(&pollable_id)
            .ok_or(PollSchedulerError::UnknownPollable(pollable_id))?;
        if pollable.rate != rate {
            pollable.rate = rate;
            pollable.next_due_ms = None;
            self.last_rebuild_ms = None;
        }
        Ok(())
    }

    /// Called when a regular subscription becomes active again. Repeated
    /// notifications do not create duplicate dibs entries.
    pub fn give_dibs(&mut self, pollable_id: u64) -> Result<(), PollSchedulerError> {
        let pollable = self.pollables.get_mut(&pollable_id)
            .ok_or(PollSchedulerError::UnknownPollable(pollable_id))?;
        pollable.next_due_ms = None;
        if !self.dibs_lifo.contains(&pollable_id)
            && self.in_flight.map(|poll| poll.pollable_id) != Some(pollable_id)
        {
            self.dibs_lifo.push(pollable_id);
        }
        Ok(())
    }

    /// Release a poll after transport teardown/reconfiguration. It is put
    /// back on the LIFO dibs stack so the new transport generation can retry it.
    pub fn retry_poll(&mut self, pollable_id: u64) -> Result<(), PollSchedulerError> {
        let pollable = self.pollables.get_mut(&pollable_id)
            .ok_or(PollSchedulerError::UnknownPollable(pollable_id))?;
        pollable.next_due_ms = None;
        if self.in_flight.map(|poll| poll.pollable_id) == Some(pollable_id) {
            self.in_flight = None;
        }
        if !self.dibs_lifo.contains(&pollable_id) {
            self.dibs_lifo.push(pollable_id);
        }
        Ok(())
    }

    /// Select one due pollable. There is at most one scheduler-issued
    /// outstanding poll; transport completion must call complete_poll().
    pub fn next_due(&mut self, now_ms: u64) -> Option<u64> {
        if !self.config.enabled || self.in_flight.is_some() {
            return None;
        }

        while let Some(pollable_id) = self.dibs_lifo.pop() {
            let Some(pollable) = self.pollables.get(&pollable_id) else { continue };
            if !pollable.enabled { continue; }
            self.in_flight = Some(InFlightPoll {
                pollable_id, scheduled_due_ms: now_ms, from_dibs: true,
            });
            return Some(pollable_id);
        }

        self.rebuild_if_due(now_ms);
        let candidate = self.pollables.iter()
            .filter(|(_, pollable)| pollable.enabled)
            .filter_map(|(id, pollable)| pollable.next_due_ms.map(|due| (*id, due)))
            .filter(|(_, due)| *due <= now_ms)
            .min_by_key(|(id, due)| (*due, *id));
        let (pollable_id, due_ms) = candidate?;
        self.in_flight = Some(InFlightPoll {
            pollable_id, scheduled_due_ms: due_ms, from_dibs: false,
        });
        Some(pollable_id)
    }

    /// Finish both successful and failed polls. A failed read remains
    /// scheduled for its next normal cycle; device/point quality is handled
    /// by the Station bridge and does not alter rate-bucket membership.
    pub fn complete_poll(
        &mut self, pollable_id: u64, now_ms: u64,
    ) -> Result<(), PollSchedulerError> {
        let in_flight = self.in_flight.take().ok_or(PollSchedulerError::NoPollInFlight)?;
        if in_flight.pollable_id != pollable_id {
            self.in_flight = Some(in_flight);
            return Err(PollSchedulerError::WrongPollCompletion {
                expected: in_flight.pollable_id, actual: pollable_id,
            });
        }
        let rate = self.pollables.get(&pollable_id)
            .ok_or(PollSchedulerError::UnknownPollable(pollable_id))?.rate;
        let interval = self.config.interval_ms(rate);
        let next = if in_flight.from_dibs {
            now_ms.saturating_add(interval)
        } else {
            let scheduled_next = in_flight.scheduled_due_ms.saturating_add(interval);
            if scheduled_next > now_ms {
                scheduled_next
            } else {
                now_ms.saturating_add(self.bucket_spacing_ms(rate))
            }
        };
        if let Some(pollable) = self.pollables.get_mut(&pollable_id) {
            pollable.next_due_ms = Some(next);
        }
        // Once the initial LIFO dibs burst drains, rebuild all rate buckets
        // together so the first regular cycle is evenly staggered.
        if in_flight.from_dibs && self.dibs_lifo.is_empty() {
            for pollable in self.pollables.values_mut() {
                pollable.next_due_ms = None;
            }
            self.last_rebuild_ms = None;
        }
        Ok(())
    }

    pub fn pollable_count(&self) -> usize { self.pollables.len() }
    pub fn dibs_count(&self) -> usize { self.dibs_lifo.len() }
    pub fn in_flight(&self) -> Option<u64> {
        self.in_flight.map(|poll| poll.pollable_id)
    }

    fn bucket_spacing_ms(&self, rate: PollRate) -> u64 {
        let count = self.pollables.values()
            .filter(|pollable| pollable.enabled && pollable.rate == rate)
            .count().max(1) as u64;
        (self.config.interval_ms(rate) / count).max(1)
    }

    fn rebuild_if_due(&mut self, now_ms: u64) {
        let should_rebuild = self.last_rebuild_ms
            .map(|last| now_ms.saturating_sub(last) >= self.config.rebuild_interval_ms)
            .unwrap_or(true);
        if !should_rebuild { return; }

        for rate in [PollRate::Fast, PollRate::Normal, PollRate::Slow] {
            let ids: Vec<u64> = self.pollables.iter()
                .filter(|(_, pollable)| pollable.enabled && pollable.rate == rate
                    && pollable.next_due_ms.is_none())
                .map(|(id, _)| *id)
                .collect();
            if ids.is_empty() { continue; }
            let spacing = self.bucket_spacing_ms(rate);
            let first_due = now_ms.saturating_add(spacing);
            for (index, id) in ids.into_iter().enumerate() {
                if let Some(pollable) = self.pollables.get_mut(&id) {
                    pollable.next_due_ms = Some(
                        first_due.saturating_add(spacing.saturating_mul(index as u64)),
                    );
                }
            }
        }
        self.last_rebuild_ms = Some(now_ms);
    }
}

/// Niagara BBasicPollGroup.getPollFrequency(): choose the fastest rate among
/// the group's subscribed ProxyExts; an empty group defaults to Slow.
pub fn effective_group_poll_frequency(rates: &[PollRate]) -> PollRate {
    rates.iter().copied().min().unwrap_or(PollRate::Slow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niagara_frequency_tags_and_default_rates_are_preserved() {
        let config = PollSchedulerConfig::default();
        assert_eq!(PollRate::from_tag("fast").unwrap(), PollRate::Fast);
        assert_eq!(PollRate::from_tag("NORMAL").unwrap(), PollRate::Normal);
        assert_eq!(PollRate::from_tag("slow").unwrap(), PollRate::Slow);
        assert_eq!(config.interval_ms(PollRate::Fast), 1_000);
        assert_eq!(config.interval_ms(PollRate::Normal), 5_000);
        assert_eq!(config.interval_ms(PollRate::Slow), 30_000);
        assert!(PollRate::from_tag("urgent").is_err());
    }

    #[test]
    fn dibs_stack_is_lifo_and_precedes_rate_buckets() {
        let mut scheduler = StationPollScheduler::new(PollSchedulerConfig::default()).unwrap();
        scheduler.subscribe(1, PollRate::Slow, 0).unwrap();
        scheduler.subscribe(2, PollRate::Fast, 0).unwrap();
        assert_eq!(scheduler.next_due(0), Some(2));
        assert_eq!(scheduler.next_due(0), None);
        scheduler.complete_poll(2, 2).unwrap();
        assert_eq!(scheduler.next_due(2), Some(1));
        scheduler.complete_poll(1, 3).unwrap();
        assert_eq!(scheduler.next_due(3), None);
    }

    #[test]
    fn regular_bucket_spreads_pollables_across_configured_interval() {
        let mut scheduler = StationPollScheduler::new(PollSchedulerConfig::default()).unwrap();
        scheduler.subscribe(1, PollRate::Normal, 0).unwrap();
        scheduler.subscribe(2, PollRate::Normal, 0).unwrap();
        assert_eq!(scheduler.next_due(0), Some(2));
        scheduler.complete_poll(2, 1).unwrap();
        assert_eq!(scheduler.next_due(1), Some(1));
        scheduler.complete_poll(1, 2).unwrap();
        assert_eq!(scheduler.next_due(2), None);
        assert_eq!(scheduler.next_due(2_502), Some(1));
        scheduler.complete_poll(1, 2_502).unwrap();
        assert_eq!(scheduler.next_due(2_500), None);
        assert_eq!(scheduler.next_due(5_002), Some(2));
    }

    #[test]
    fn rates_are_configurable_and_not_assumed_to_be_ordered_by_duration() {
        let config = PollSchedulerConfig {
            fast_rate_ms: 9_000,
            normal_rate_ms: 2_000,
            slow_rate_ms: 500,
            ..PollSchedulerConfig::default()
        };
        let mut scheduler = StationPollScheduler::new(config).unwrap();
        scheduler.subscribe(1, PollRate::Fast, 0).unwrap();
        scheduler.subscribe(2, PollRate::Normal, 0).unwrap();
        scheduler.subscribe(3, PollRate::Slow, 0).unwrap();
        assert_eq!(scheduler.next_due(0), Some(3));
        scheduler.complete_poll(3, 0).unwrap();
        assert_eq!(scheduler.next_due(0), Some(2));
        scheduler.complete_poll(2, 0).unwrap();
        assert_eq!(scheduler.next_due(0), Some(1));
    }

    #[test]
    fn poll_disable_suspends_without_dropping_registrations() {
        let mut scheduler = StationPollScheduler::new(PollSchedulerConfig::default()).unwrap();
        scheduler.subscribe(7, PollRate::Fast, 0).unwrap();
        scheduler.set_enabled(false);
        assert_eq!(scheduler.next_due(0), None);
        assert_eq!(scheduler.pollable_count(), 1);
        scheduler.set_enabled(true);
        assert_eq!(scheduler.next_due(0), Some(7));
    }

    #[test]
    fn group_frequency_is_fastest_subscribed_proxy_rate() {
        assert_eq!(
            effective_group_poll_frequency(&[PollRate::Slow, PollRate::Normal, PollRate::Fast]),
            PollRate::Fast,
        );
        assert_eq!(effective_group_poll_frequency(&[]), PollRate::Slow);
    }

    #[test]
    fn transport_reset_requeues_inflight_proxy_on_dibs_stack() {
        let mut scheduler = StationPollScheduler::new(PollSchedulerConfig::default()).unwrap();
        scheduler.subscribe(41, PollRate::Normal, 0).unwrap();
        assert_eq!(scheduler.next_due(10), Some(41));
        assert_eq!(scheduler.in_flight(), Some(41));
        scheduler.retry_poll(41).unwrap();
        assert_eq!(scheduler.in_flight(), None);
        assert_eq!(scheduler.dibs_count(), 1);
        assert_eq!(scheduler.next_due(11), Some(41));
    }

    #[test]
    fn invalid_config_and_wrong_completion_are_rejected() {
        let invalid = PollSchedulerConfig { fast_rate_ms: 0, ..PollSchedulerConfig::default() };
        assert_eq!(StationPollScheduler::new(invalid).unwrap_err(), PollSchedulerError::ZeroInterval);
        let mut scheduler = StationPollScheduler::new(PollSchedulerConfig::default()).unwrap();
        scheduler.subscribe(1, PollRate::Normal, 0).unwrap();
        assert_eq!(scheduler.next_due(0), Some(1));
        assert_eq!(
            scheduler.complete_poll(99, 1).unwrap_err(),
            PollSchedulerError::WrongPollCompletion { expected: 1, actual: 99 },
        );
        assert_eq!(scheduler.in_flight(), Some(1));
    }
}

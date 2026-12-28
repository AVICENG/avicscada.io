//! Niagara bacnetUtil metrics and wiretap contracts ported to Rust.
//!
//! Covers BReceivedBytes/BSentBytes, BReceivedMessages/BSentMessages,
//! BAverageLatency, BTokens, BForwardingWiretap and BForwardedMessageSink.
//! C Worker reports protocol counters and may forward raw frames; Station owns
//! aggregation, reset semantics, bounded diagnostics and configuration.
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::IpAddr;

pub const BACNET_DIAGNOSTIC_SAMPLE_CAPACITY: usize = 4_096;
pub const BACNET_WIRETAP_MAX_FRAME_BYTES: usize = 1_600;

/// Value type for Niagara BTokens' optional parseAllMetrics properties.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum BacnetMstpMetricValue {
    Number(f64),
    Text(String),
}

/// Parsed MS/TP driver metrics file. Niagara reads one line per "name:value"
/// pair; receivedTokens/generatedTokens are always consumed, while other
/// keys are exposed only when parseAllMetrics is enabled.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetMstpMetricsSnapshot {
    pub received_tokens: u64,
    pub generated_tokens: u64,
    pub additional_metrics: std::collections::BTreeMap<String, BacnetMstpMetricValue>,
}

impl BacnetMstpMetricsSnapshot {
    pub fn parse(
        input: &str,
        parse_all_metrics: bool,
    ) -> Result<Self, BacnetDiagnosticsError> {
        let mut snapshot = Self::default();
        for line in input.lines() {
            // Niagara BTokens.isLineValid(): blank lines and lines beginning
            // with the five-dash separator are ignored without trimming first.
            if line.is_empty() || line.starts_with("-----") {
                continue;
            }
            // Java String.split(":") discards trailing empty fields and then
            // uses only fields zero and one, even if a value contains colons.
            let mut fields = line.split(':').collect::<Vec<_>>();
            while fields.last().is_some_and(|field| field.is_empty()) {
                fields.pop();
            }
            if fields.len() < 2 {
                continue;
            }
            let mut key = fields[0].trim().to_lowercase();
            if key.is_empty() {
                continue;
            }
            if key.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                key.insert(0, 'n');
            }
            let value = fields[1].trim();
            if key.eq_ignore_ascii_case("receivedtokens") {
                snapshot.received_tokens = value
                    .parse::<i64>()
                    .ok()
                    .filter(|value| *value >= 0)
                    .ok_or(BacnetDiagnosticsError::InvalidMstpMetric)? as u64;
            } else if key.eq_ignore_ascii_case("generatedtokens") {
                snapshot.generated_tokens = value
                    .parse::<i64>()
                    .ok()
                    .filter(|value| *value >= 0)
                    .ok_or(BacnetDiagnosticsError::InvalidMstpMetric)? as u64;
            } else if parse_all_metrics {
                let metric = match value.parse::<f64>() {
                    Ok(number) if number.is_finite() => BacnetMstpMetricValue::Number(number),
                    Ok(_) => return Err(BacnetDiagnosticsError::InvalidMstpMetric),
                    Err(_) => BacnetMstpMetricValue::Text(value.to_owned()),
                };
                snapshot.additional_metrics.insert(key, metric);
            }
        }
        Ok(snapshot)
    }

    /// Replace the MS/TP token counters from one authoritative driver sample.
    /// The caller must fence the sample by Station generation before applying it.
    pub fn apply_to_counters(&self, counters: &mut BacnetTrafficCounters) {
        counters.received_tokens = self.received_tokens;
        counters.generated_tokens = self.generated_tokens;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTrafficCounters {
    pub received_bytes: u64,
    pub sent_bytes: u64,
    pub received_messages: u64,
    pub sent_messages: u64,
    pub received_tokens: u64,
    pub generated_tokens: u64,
}

impl BacnetTrafficCounters {
    pub fn receive(&mut self, bytes: usize) {
        self.received_bytes = self.received_bytes.saturating_add(bytes as u64);
        self.received_messages = self.received_messages.saturating_add(1);
    }

    pub fn send(&mut self, bytes: usize) {
        self.sent_bytes = self.sent_bytes.saturating_add(bytes as u64);
        self.sent_messages = self.sent_messages.saturating_add(1);
    }

    pub fn token_received(&mut self) {
        self.received_tokens = self.received_tokens.saturating_add(1);
    }

    pub fn token_generated(&mut self) {
        self.generated_tokens = self.generated_tokens.saturating_add(1);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTrafficRates {
    pub received_bytes_per_second: f64,
    pub sent_bytes_per_second: f64,
    pub received_messages_per_second: f64,
    pub sent_messages_per_second: f64,
    pub received_tokens_per_second: f64,
    pub generated_tokens_per_second: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTrafficSample {
    pub monotonic_time_ms: u64,
    pub counters: BacnetTrafficCounters,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetTrafficMonitor {
    pub counters: BacnetTrafficCounters,
    pub last_sample: Option<BacnetTrafficSample>,
    pub rates: BacnetTrafficRates,
    pub sample_count: u64,
}

impl Default for BacnetTrafficMonitor {
    fn default() -> Self {
        Self {
            counters: BacnetTrafficCounters::default(),
            last_sample: None,
            rates: BacnetTrafficRates::default(),
            sample_count: 0,
        }
    }
}

impl BacnetTrafficMonitor {
    pub fn sample(
        &mut self,
        monotonic_time_ms: u64,
    ) -> Result<BacnetTrafficRates, BacnetDiagnosticsError> {
        if let Some(previous) = self.last_sample {
            let elapsed = monotonic_time_ms
                .checked_sub(previous.monotonic_time_ms)
                .filter(|elapsed| *elapsed > 0)
                .ok_or(BacnetDiagnosticsError::NonMonotonicClock)?;
            let seconds = elapsed as f64 / 1_000.0;
            let delta = |current: u64, old: u64| current.saturating_sub(old) as f64 / seconds;
            self.rates = BacnetTrafficRates {
                received_bytes_per_second: delta(
                    self.counters.received_bytes,
                    previous.counters.received_bytes,
                ),
                sent_bytes_per_second: delta(
                    self.counters.sent_bytes,
                    previous.counters.sent_bytes,
                ),
                received_messages_per_second: delta(
                    self.counters.received_messages,
                    previous.counters.received_messages,
                ),
                sent_messages_per_second: delta(
                    self.counters.sent_messages,
                    previous.counters.sent_messages,
                ),
                received_tokens_per_second: delta(
                    self.counters.received_tokens,
                    previous.counters.received_tokens,
                ),
                generated_tokens_per_second: delta(
                    self.counters.generated_tokens,
                    previous.counters.generated_tokens,
                ),
            };
        }
        self.last_sample = Some(BacnetTrafficSample {
            monotonic_time_ms,
            counters: self.counters,
        });
        self.sample_count = self.sample_count.saturating_add(1);
        Ok(self.rates)
    }

    /// Reject corrupted persisted monitor state before Station restores it.
    /// Counters are monotonic within one monitor epoch; the last sample may
    /// never be ahead of the live counters or carry a future rate value.
    pub fn validate_snapshot(&self) -> Result<(), BacnetDiagnosticsError> {
        let rates = [
            self.rates.received_bytes_per_second,
            self.rates.sent_bytes_per_second,
            self.rates.received_messages_per_second,
            self.rates.sent_messages_per_second,
            self.rates.received_tokens_per_second,
            self.rates.generated_tokens_per_second,
        ];
        if rates.iter().any(|rate| !rate.is_finite() || *rate < 0.0) {
            return Err(BacnetDiagnosticsError::InvalidTrafficSnapshot);
        }
        match (self.sample_count, self.last_sample) {
            (0, None) => Ok(()),
            (0, Some(_)) | (_, None) => Err(BacnetDiagnosticsError::InvalidTrafficSnapshot),
            (_, Some(sample))
                if sample.counters.received_bytes <= self.counters.received_bytes
                    && sample.counters.sent_bytes <= self.counters.sent_bytes
                    && sample.counters.received_messages <= self.counters.received_messages
                    && sample.counters.sent_messages <= self.counters.sent_messages
                    && sample.counters.received_tokens <= self.counters.received_tokens
                    && sample.counters.generated_tokens <= self.counters.generated_tokens =>
            {
                Ok(())
            }
            _ => Err(BacnetDiagnosticsError::InvalidTrafficSnapshot),
        }
    }

    pub fn reset(&mut self) {
        self.counters.reset();
        self.last_sample = None;
        self.rates = BacnetTrafficRates::default();
        self.sample_count = 0;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAverageLatency {
    pub alpha: f64,
    pub min_ms: Option<u64>,
    pub max_ms: Option<u64>,
    pub count: u64,
    pub average_ms: f64,
}

impl Default for BacnetAverageLatency {
    fn default() -> Self {
        Self {
            alpha: 0.5,
            min_ms: None,
            max_ms: None,
            count: 0,
            average_ms: 0.0,
        }
    }
}

impl BacnetAverageLatency {
    pub fn validate(&self) -> Result<(), BacnetDiagnosticsError> {
        if !self.alpha.is_finite()
            || !(0.0..=1.0).contains(&self.alpha)
            || !self.average_ms.is_finite()
            || self.average_ms < 0.0
        {
            return Err(BacnetDiagnosticsError::InvalidLatencyConfig);
        }
        Ok(())
    }

    /// Niagara BAverageLatency uses an exponential moving average:
    /// new = sample*alpha + previous*(1-alpha), with first sample direct.
    pub fn record(&mut self, latency_ms: u64) -> Result<(), BacnetDiagnosticsError> {
        self.validate()?;
        self.min_ms = Some(self.min_ms.map_or(latency_ms, |old| old.min(latency_ms)));
        self.max_ms = Some(self.max_ms.map_or(latency_ms, |old| old.max(latency_ms)));
        self.average_ms = if self.count == 0 {
            latency_ms as f64
        } else {
            latency_ms as f64 * self.alpha + self.average_ms * (1.0 - self.alpha)
        };
        self.count = self
            .count
            .checked_add(1)
            .ok_or(BacnetDiagnosticsError::CounterExhausted)?;
        Ok(())
    }

    /// Validate persisted metrics before restoring them after a Station restart.
    pub fn validate_snapshot(&self) -> Result<(), BacnetDiagnosticsError> {
        self.validate()?;
        match (self.count, self.min_ms, self.max_ms) {
            (0, None, None) if self.average_ms == 0.0 => Ok(()),
            (0, _, _) => Err(BacnetDiagnosticsError::InvalidLatencySnapshot),
            (_, Some(minimum), Some(maximum))
                if minimum <= maximum
                    && self.average_ms >= minimum as f64
                    && self.average_ms <= maximum as f64 =>
            {
                Ok(())
            }
            _ => Err(BacnetDiagnosticsError::InvalidLatencySnapshot),
        }
    }

    pub fn reset(&mut self) {
        self.min_ms = None;
        self.max_ms = None;
        self.count = 0;
        self.average_ms = 0.0;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetWiretapDirection {
    Incoming,
    Outgoing,
    Both,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWiretapConfig {
    pub enabled: bool,
    pub destination: IpAddr,
    pub port: u16,
    pub direction: BacnetWiretapDirection,
    pub include_forwarded_npdu: bool,
    pub generation: u64,
}

impl BacnetWiretapConfig {
    /// Apply Niagara wiretap direction and forwarded-message filters before
    /// retaining a frame. The Worker still performs the actual frame capture.
    pub fn captures(&self, direction: BacnetWiretapDirection, forwarded: bool) -> bool {
        if !self.enabled || (forwarded && !self.include_forwarded_npdu) {
            return false;
        }
        matches!(
            (self.direction, direction),
            (
                BacnetWiretapDirection::Both,
                BacnetWiretapDirection::Incoming | BacnetWiretapDirection::Outgoing
            ) | (
                BacnetWiretapDirection::Incoming,
                BacnetWiretapDirection::Incoming
            ) | (
                BacnetWiretapDirection::Outgoing,
                BacnetWiretapDirection::Outgoing
            )
        )
    }

    pub fn validate(&self) -> Result<(), BacnetDiagnosticsError> {
        if self.port == 0 || self.generation == 0 {
            return Err(BacnetDiagnosticsError::InvalidWiretapConfig);
        }
        if self.destination.is_multicast()
            || self.destination.is_unspecified()
            || self.destination == IpAddr::V4(std::net::Ipv4Addr::BROADCAST)
        {
            return Err(BacnetDiagnosticsError::InvalidWiretapDestination);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWiretapFrame {
    pub sequence: u64,
    pub monotonic_time_ms: u64,
    pub port_id: String,
    pub direction: BacnetWiretapDirection,
    pub source: Option<String>,
    pub destination: Option<String>,
    pub forwarded: bool,
    pub frame: Vec<u8>,
}

impl BacnetWiretapFrame {
    pub fn validate(&self) -> Result<(), BacnetDiagnosticsError> {
        if self.sequence == 0
            || self.port_id.is_empty()
            || self.port_id.len() > 128
            || self.frame.is_empty()
            || self.frame.len() > BACNET_WIRETAP_MAX_FRAME_BYTES
            || self.source.as_ref().is_some_and(|s| s.len() > 128)
            || self.destination.as_ref().is_some_and(|s| s.len() > 128)
        {
            return Err(BacnetDiagnosticsError::InvalidWiretapFrame);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWiretapBuffer {
    pub capacity: usize,
    pub dropped_frames: u64,
    pub frames: VecDeque<BacnetWiretapFrame>,
    /// Monotonic capture watermarks survive draining and ring eviction.
    /// Defaults preserve compatibility with snapshots written before these
    /// fields existed; the first accepted frame seeds the watermark.
    #[serde(default)]
    pub last_sequence: Option<u64>,
    #[serde(default)]
    pub last_monotonic_time_ms: Option<u64>,
}

impl BacnetWiretapBuffer {
    pub fn new(capacity: usize) -> Result<Self, BacnetDiagnosticsError> {
        if capacity == 0 || capacity > BACNET_DIAGNOSTIC_SAMPLE_CAPACITY {
            return Err(BacnetDiagnosticsError::InvalidBufferCapacity);
        }
        Ok(Self {
            capacity,
            dropped_frames: 0,
            frames: VecDeque::with_capacity(capacity),
            last_sequence: None,
            last_monotonic_time_ms: None,
        })
    }

    /// Validate a persisted sink before restoring it. Retained frames must
    /// be valid, ordered by sequence and monotonic time, and fit the configured
    /// bounded ring. This prevents a corrupt snapshot from replaying stale
    /// captures or bypassing the configured memory ceiling.
    pub fn validate_snapshot(&self) -> Result<(), BacnetDiagnosticsError> {
        if self.capacity == 0
            || self.capacity > BACNET_DIAGNOSTIC_SAMPLE_CAPACITY
            || self.frames.len() > self.capacity
        {
            return Err(BacnetDiagnosticsError::InvalidWiretapSnapshot);
        }
        let mut previous: Option<&BacnetWiretapFrame> = None;
        for frame in &self.frames {
            frame.validate()?;
            if let Some(prior) = previous {
                if frame.sequence <= prior.sequence
                    || frame.monotonic_time_ms < prior.monotonic_time_ms
                {
                    return Err(BacnetDiagnosticsError::InvalidWiretapSnapshot);
                }
            }
            previous = Some(frame);
        }
        if let Some(last) = self.frames.back() {
            if self
                .last_sequence
                .is_some_and(|sequence| sequence < last.sequence)
                || self
                    .last_monotonic_time_ms
                    .is_some_and(|timestamp| timestamp < last.monotonic_time_ms)
            {
                return Err(BacnetDiagnosticsError::InvalidWiretapSnapshot);
            }
        }
        if self.last_sequence.is_some() != self.last_monotonic_time_ms.is_some()
            || self.last_sequence == Some(0)
        {
            return Err(BacnetDiagnosticsError::InvalidWiretapSnapshot);
        }
        Ok(())
    }

    pub fn push(&mut self, frame: BacnetWiretapFrame) -> Result<(), BacnetDiagnosticsError> {
        frame.validate()?;
        let previous_sequence = self
            .last_sequence
            .or_else(|| self.frames.back().map(|f| f.sequence));
        let previous_time = self
            .last_monotonic_time_ms
            .or_else(|| self.frames.back().map(|f| f.monotonic_time_ms));
        if previous_sequence.is_some_and(|sequence| frame.sequence <= sequence)
            || previous_time.is_some_and(|timestamp| frame.monotonic_time_ms < timestamp)
        {
            return Err(BacnetDiagnosticsError::NonMonotonicWiretapFrame);
        }
        if self.frames.len() == self.capacity {
            self.frames.pop_front();
            self.dropped_frames = self.dropped_frames.saturating_add(1);
        }
        self.last_sequence = Some(frame.sequence);
        self.last_monotonic_time_ms = Some(frame.monotonic_time_ms);
        self.frames.push_back(frame);
        Ok(())
    }

    /// Niagara ForwardedMessageSink behavior: apply the active wiretap
    /// configuration before retaining a frame. A stale Station generation
    /// must never leak frames into the current diagnostic stream.
    pub fn push_configured(
        &mut self,
        config: &BacnetWiretapConfig,
        station_generation: u64,
        frame: BacnetWiretapFrame,
    ) -> Result<bool, BacnetDiagnosticsError> {
        config.validate()?;
        if station_generation == 0 || config.generation != station_generation {
            return Err(BacnetDiagnosticsError::StaleWiretapGeneration);
        }
        if !config.captures(frame.direction, frame.forwarded) {
            return Ok(false);
        }
        self.push(frame)?;
        Ok(true)
    }

    pub fn drain(&mut self, maximum: usize) -> Vec<BacnetWiretapFrame> {
        let count = maximum.min(self.frames.len());
        self.frames.drain(..count).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetDiagnosticsError {
    NonMonotonicClock,
    InvalidLatencyConfig,
    CounterExhausted,
    InvalidWiretapConfig,
    InvalidWiretapDestination,
    InvalidWiretapFrame,
    InvalidBufferCapacity,
    InvalidLatencySnapshot,
    InvalidTrafficSnapshot,
    StaleWiretapGeneration,
    NonMonotonicWiretapFrame,
    InvalidWiretapSnapshot,
    InvalidMstpMetric,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn mstp_metrics_parser_matches_niagara_token_and_optional_metric_rules() {
        let parsed = BacnetMstpMetricsSnapshot::parse(
            "----- MS/TP metrics -----\nreceivedTokens: 12\ngeneratedTokens: 7\nFrame Errors: 3.5\n2nd Metric: active\ninvalid-line\n",
            true,
        ).unwrap();
        assert_eq!(parsed.received_tokens, 12);
        assert_eq!(parsed.generated_tokens, 7);
        assert_eq!(
            parsed.additional_metrics.get("frame errors"),
            Some(&BacnetMstpMetricValue::Number(3.5))
        );
        assert_eq!(
            parsed.additional_metrics.get("n2nd metric"),
            Some(&BacnetMstpMetricValue::Text("active".into()))
        );
        let mut counters = BacnetTrafficCounters::default();
        parsed.apply_to_counters(&mut counters);
        assert_eq!(counters.received_tokens, 12);
        assert_eq!(counters.generated_tokens, 7);
    }

    #[test]
    fn mstp_metrics_parser_skips_unknown_keys_unless_parse_all_is_enabled() {
        let parsed = BacnetMstpMetricsSnapshot::parse(
            "receivedTokens: 5\nOther: 2.5\n",
            false,
        ).unwrap();
        assert_eq!(parsed.received_tokens, 5);
        assert!(parsed.additional_metrics.is_empty());
    }

    #[test]
    fn mstp_metrics_parser_rejects_negative_or_non_finite_token_and_numeric_values() {
        assert_eq!(
            BacnetMstpMetricsSnapshot::parse("receivedTokens: -1\n", false),
            Err(BacnetDiagnosticsError::InvalidMstpMetric)
        );
        assert_eq!(
            BacnetMstpMetricsSnapshot::parse("Other: NaN\n", true),
            Err(BacnetDiagnosticsError::InvalidMstpMetric)
        );
    }

    #[test]
    fn wiretap_applies_enabled_direction_and_forwarded_filters() {
        let config = BacnetWiretapConfig {
            enabled: true,
            destination: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)),
            port: 47809,
            direction: BacnetWiretapDirection::Incoming,
            include_forwarded_npdu: false,
            generation: 1,
        };
        assert!(config.captures(BacnetWiretapDirection::Incoming, false));
        assert!(!config.captures(BacnetWiretapDirection::Outgoing, false));
        assert!(!config.captures(BacnetWiretapDirection::Incoming, true));
    }

    #[test]
    fn latency_snapshot_rejects_inconsistent_aggregates() {
        let valid = BacnetAverageLatency {
            alpha: 0.5,
            min_ms: Some(10),
            max_ms: Some(40),
            count: 3,
            average_ms: 20.0,
        };
        assert!(valid.validate_snapshot().is_ok());
        let invalid = BacnetAverageLatency {
            average_ms: 50.0,
            ..valid
        };
        assert_eq!(
            invalid.validate_snapshot(),
            Err(BacnetDiagnosticsError::InvalidLatencySnapshot)
        );
    }

    #[test]
    fn traffic_snapshot_rejects_counter_regression_and_non_finite_rates() {
        let mut monitor = BacnetTrafficMonitor::default();
        monitor.counters.receive(100);
        monitor.sample(10).unwrap();
        monitor.counters.receive(20);
        assert!(monitor.validate_snapshot().is_ok());
        monitor.counters.received_bytes = 99;
        assert_eq!(
            monitor.validate_snapshot(),
            Err(BacnetDiagnosticsError::InvalidTrafficSnapshot)
        );
        monitor.counters.received_bytes = 120;
        monitor.rates.received_bytes_per_second = f64::NAN;
        assert_eq!(
            monitor.validate_snapshot(),
            Err(BacnetDiagnosticsError::InvalidTrafficSnapshot)
        );
    }

    #[test]
    fn configured_wiretap_filters_and_fences_frames_by_station_generation() {
        let config = BacnetWiretapConfig {
            enabled: true,
            destination: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)),
            port: 47809,
            direction: BacnetWiretapDirection::Incoming,
            include_forwarded_npdu: false,
            generation: 7,
        };
        let frame = |sequence, forwarded| BacnetWiretapFrame {
            sequence,
            monotonic_time_ms: sequence,
            port_id: "ip/eth0".to_owned(),
            direction: BacnetWiretapDirection::Incoming,
            source: None,
            destination: None,
            forwarded,
            frame: vec![1, 2, 3],
        };
        let mut buffer = BacnetWiretapBuffer::new(4).unwrap();
        assert_eq!(
            buffer.push_configured(&config, 6, frame(1, false)),
            Err(BacnetDiagnosticsError::StaleWiretapGeneration)
        );
        assert_eq!(
            buffer.push_configured(&config, 7, frame(1, true)),
            Ok(false)
        );
        assert_eq!(
            buffer.push_configured(&config, 7, frame(2, false)),
            Ok(true)
        );
        assert_eq!(buffer.frames.len(), 1);
    }

    #[test]
    fn wiretap_buffer_counts_evicted_frames() {
        let mut buffer = BacnetWiretapBuffer::new(1).unwrap();
        let frame = |sequence| BacnetWiretapFrame {
            sequence,
            monotonic_time_ms: sequence,
            port_id: "bacnet-ip-0".to_string(),
            direction: BacnetWiretapDirection::Incoming,
            source: None,
            destination: None,
            forwarded: false,
            frame: vec![1, 2, 3],
        };
        buffer.push(frame(1)).unwrap();
        buffer.push(frame(2)).unwrap();
        assert_eq!(buffer.dropped_frames, 1);
        assert_eq!(buffer.validate_snapshot(), Ok(()));
        assert_eq!(buffer.drain(1)[0].sequence, 2);
    }

    #[test]
    fn wiretap_watermarks_reject_replay_after_drain_and_eviction() {
        let mut buffer = BacnetWiretapBuffer::new(1).unwrap();
        let frame = |sequence, monotonic_time_ms| BacnetWiretapFrame {
            sequence,
            monotonic_time_ms,
            port_id: "ip/eth0".to_string(),
            direction: BacnetWiretapDirection::Incoming,
            source: None,
            destination: None,
            forwarded: false,
            frame: vec![1, 2, 3],
        };
        buffer.push(frame(10, 100)).unwrap();
        buffer.push(frame(11, 101)).unwrap(); // evicts sequence 10
        assert_eq!(buffer.drain(1).len(), 1);
        assert!(buffer.frames.is_empty());
        assert_eq!(
            buffer.push(frame(10, 102)),
            Err(BacnetDiagnosticsError::NonMonotonicWiretapFrame)
        );
        assert_eq!(
            buffer.push(frame(12, 100)),
            Err(BacnetDiagnosticsError::NonMonotonicWiretapFrame)
        );
        buffer.push(frame(12, 102)).unwrap();
        assert_eq!(buffer.last_sequence, Some(12));
        assert_eq!(buffer.last_monotonic_time_ms, Some(102));
        assert_eq!(buffer.validate_snapshot(), Ok(()));
    }

    #[test]
    fn wiretap_rejects_inconsistent_persisted_watermarks() {
        let mut buffer = BacnetWiretapBuffer::new(2).unwrap();
        buffer
            .push(BacnetWiretapFrame {
                sequence: 4,
                monotonic_time_ms: 40,
                port_id: "ip/eth0".to_string(),
                direction: BacnetWiretapDirection::Incoming,
                source: None,
                destination: None,
                forwarded: false,
                frame: vec![1],
            })
            .unwrap();
        buffer.last_sequence = Some(3);
        assert_eq!(
            buffer.validate_snapshot(),
            Err(BacnetDiagnosticsError::InvalidWiretapSnapshot)
        );
    }

    #[test]
    fn wiretap_rejects_replayed_or_time_regressing_frames() {
        let mut buffer = BacnetWiretapBuffer::new(4).unwrap();
        let frame = |sequence, monotonic_time_ms| BacnetWiretapFrame {
            sequence,
            monotonic_time_ms,
            port_id: "mstp/rs485-0".to_string(),
            direction: BacnetWiretapDirection::Incoming,
            source: None,
            destination: None,
            forwarded: false,
            frame: vec![1, 2, 3],
        };
        buffer.push(frame(10, 100)).unwrap();
        assert_eq!(
            buffer.push(frame(10, 101)),
            Err(BacnetDiagnosticsError::NonMonotonicWiretapFrame)
        );
        assert_eq!(
            buffer.push(frame(11, 99)),
            Err(BacnetDiagnosticsError::NonMonotonicWiretapFrame)
        );
        buffer.frames.push_back(frame(9, 102));
        assert_eq!(
            buffer.validate_snapshot(),
            Err(BacnetDiagnosticsError::InvalidWiretapSnapshot)
        );
    }
}

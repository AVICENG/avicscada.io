//! Generation-fenced Host lifecycle for Niagara BModbusTcpGateway.
//!
//! The gateway owns one shared TCP socket for all child Unit IDs. This Host
//! lifecycle reuses the same bounded TCP socket adapter as the direct client;
//! the Station gateway owns MBAP correlation, Unit-ID routing and point state.
use std::time::Duration;

use crate::profiles::{TcpClientNetworkConfig, TcpGatewayConfig};
use crate::tcp_client_host_adapter::{TcpClientHostAdapter, TcpClientHostIoError, TcpClientSocketRead};
use crate::tcp_gateway::TcpGatewayStationRuntime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpGatewayHostPhase { Stopped, Connected, Backoff }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpGatewayHostError {
    StaleGeneration { expected: u64, actual: u64 },
    StaleConfigRevision { expected: u64, actual: u64 },
    InvalidConfigRevision { current: u64, next: u64 },
    NotRunning,
    RetryNotDue { retry_at_ms: u64 },
    Socket(TcpClientHostIoError),
    Station(String),
}
impl From<TcpClientHostIoError> for TcpGatewayHostError {
    fn from(value: TcpClientHostIoError) -> Self { Self::Socket(value) }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TcpGatewayHostPumpReport {
    pub received_bytes: usize,
    pub delivered_station_updates: usize,
    pub expired_child_spans: Vec<(u8, usize)>,
    pub written_bytes: usize,
    pub pending_transmit_bytes: usize,
}

#[derive(Debug)]
pub struct TcpGatewayHostLifecycle {
    adapter: Option<TcpClientHostAdapter>,
    phase: TcpGatewayHostPhase,
    generation: u64,
    config_revision: u64,
    attempts: u32,
    retry_at_ms: Option<u64>,
    last_error: Option<String>,
}
impl Default for TcpGatewayHostLifecycle {
    fn default() -> Self {
        Self {
            adapter: None, phase: TcpGatewayHostPhase::Stopped,
            generation: 0, config_revision: 0, attempts: 0,
            retry_at_ms: None, last_error: None,
        }
    }
}
impl TcpGatewayHostLifecycle {
    pub fn phase(&self) -> TcpGatewayHostPhase { self.phase }
    pub fn generation(&self) -> u64 { self.generation }
    pub fn config_revision(&self) -> u64 { self.config_revision }
    pub fn retry_at_ms(&self) -> Option<u64> { self.retry_at_ms }
    pub fn last_error(&self) -> Option<&str> { self.last_error.as_deref() }

    pub fn activate(
        &mut self,
        generation: u64,
        config_revision: u64,
        network: &TcpClientNetworkConfig,
        station: &mut TcpGatewayStationRuntime,
    ) -> Result<(), TcpGatewayHostError> {
        self.adapter = None;
        self.generation = generation;
        self.config_revision = config_revision;
        self.attempts = 0;
        self.retry_at_ms = None;
        self.last_error = None;
        station.begin_connect(true)
            .map_err(|error| TcpGatewayHostError::Station(format!("{error:?}")))?;
        match Self::open(&station.gateway().config, network) {
            Ok(adapter) => {
                self.adapter = Some(adapter);
                station.connected();
                self.phase = TcpGatewayHostPhase::Connected;
                Ok(())
            }
            Err(error) => {
                station.connect_failed(format!("{error:?}"));
                self.phase = TcpGatewayHostPhase::Backoff;
                self.attempts = 1;
                self.retry_at_ms = Some(0);
                self.last_error = Some(format!("{error:?}"));
                Err(error.into())
            }
        }
    }

    /// Niagara changed(ipAddress/port): Station retires all child polls and
    /// updates the shared endpoint; Host releases the one socket before retry.
    pub fn apply_endpoint_change(
        &mut self,
        generation: u64,
        current_revision: u64,
        next_revision: u64,
        ip_address: impl Into<String>,
        port: u16,
        now_ms: u64,
        station: &mut TcpGatewayStationRuntime,
    ) -> Result<bool, TcpGatewayHostError> {
        self.check_identity(generation, current_revision)?;
        if next_revision <= current_revision {
            return Err(TcpGatewayHostError::InvalidConfigRevision {
                current: current_revision, next: next_revision,
            });
        }
        let changed = station.update_endpoint(ip_address, port);
        self.config_revision = next_revision;
        if changed {
            self.adapter = None;
            self.phase = TcpGatewayHostPhase::Backoff;
            self.retry_at_ms = Some(now_ms);
            self.attempts = 0;
        }
        Ok(changed)
    }

    pub fn retry(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        network: &TcpClientNetworkConfig,
        station: &mut TcpGatewayStationRuntime,
    ) -> Result<(), TcpGatewayHostError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != TcpGatewayHostPhase::Backoff {
            return Err(TcpGatewayHostError::NotRunning);
        }
        let retry_at = self.retry_at_ms.unwrap_or(u64::MAX);
        if now_ms < retry_at {
            return Err(TcpGatewayHostError::RetryNotDue { retry_at_ms: retry_at });
        }
        station.begin_connect(true)
            .map_err(|error| TcpGatewayHostError::Station(format!("{error:?}")))?;
        match Self::open(&station.gateway().config, network) {
            Ok(adapter) => {
                self.adapter = Some(adapter);
                station.connected();
                self.phase = TcpGatewayHostPhase::Connected;
                self.attempts = 0;
                self.retry_at_ms = None;
                self.last_error = None;
                Ok(())
            }
            Err(error) => {
                station.connect_failed(format!("{error:?}"));
                self.attempts = self.attempts.saturating_add(1);
                let delay = Self::backoff_delay(self.attempts, base_delay_ms, maximum_delay_ms);
                self.retry_at_ms = Some(now_ms.saturating_add(delay));
                self.last_error = Some(format!("{error:?}"));
                Err(error.into())
            }
        }
    }

    pub fn pump_read(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        station: &mut TcpGatewayStationRuntime,
    ) -> Result<Option<usize>, TcpGatewayHostError> {
        self.check_identity(generation, config_revision)?;
        let read = self.adapter.as_mut()
            .ok_or(TcpGatewayHostError::NotRunning)?.read_ready();
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                self.adapter = None;
                station.disconnected();
                self.schedule_retry(now_ms, base_delay_ms, maximum_delay_ms, format!("{error:?}"));
                return Err(error.into());
            }
        };
        match read {
            TcpClientSocketRead::Data(bytes) => station.receive(&bytes)
                .map(Some).map_err(|error| TcpGatewayHostError::Station(format!("{error:?}"))),
            TcpClientSocketRead::WouldBlock => Ok(None),
            TcpClientSocketRead::Closed => {
                self.adapter = None;
                station.disconnected();
                self.schedule_retry(now_ms, base_delay_ms, maximum_delay_ms,
                    "remote TCP gateway closed the connection".to_owned());
                Ok(None)
            }
        }
    }

    /// One complete Niagara TCP Gateway service cycle over its single shared
    /// socket: bounded read, MBAP/Unit-ID dispatch into Station child devices,
    /// poll timeout retirement, and one bounded partial-write flush.
    pub fn pump_station(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        request_timeout_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        station: &mut TcpGatewayStationRuntime,
    ) -> Result<TcpGatewayHostPumpReport, TcpGatewayHostError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != TcpGatewayHostPhase::Connected {
            return Err(TcpGatewayHostError::NotRunning);
        }

        let read = self.adapter.as_mut()
            .ok_or(TcpGatewayHostError::NotRunning)?.read_ready();
        let mut report = TcpGatewayHostPumpReport::default();
        match read {
            Err(error) => {
                self.enter_backoff(
                    now_ms, base_delay_ms, maximum_delay_ms, format!("{error:?}"), station,
                );
                return Err(error.into());
            }
            Ok(TcpClientSocketRead::Closed) => {
                self.enter_backoff(
                    now_ms, base_delay_ms, maximum_delay_ms,
                    "remote TCP gateway closed the connection".to_owned(), station,
                );
                return Ok(report);
            }
            Ok(TcpClientSocketRead::WouldBlock) => {}
            Ok(TcpClientSocketRead::Data(bytes)) => {
                report.received_bytes = bytes.len();
                report.delivered_station_updates = station.receive(&bytes)
                    .map_err(|error| TcpGatewayHostError::Station(format!("{error:?}")))?;
            }
        }

        report.expired_child_spans = station.expire_timeouts(now_ms, request_timeout_ms)
            .map_err(|error| TcpGatewayHostError::Station(format!("{error:?}")))?;

        let flush = self.adapter.as_mut()
            .ok_or(TcpGatewayHostError::NotRunning)?.flush_writable();
        match flush {
            Ok(written) => report.written_bytes = written,
            Err(error) => {
                self.enter_backoff(
                    now_ms, base_delay_ms, maximum_delay_ms, format!("{error:?}"), station,
                );
                return Err(error.into());
            }
        }
        report.pending_transmit_bytes = self.adapter.as_ref()
            .map(|adapter| adapter.queued_write_bytes()).unwrap_or(0);
        Ok(report)
    }

    fn enter_backoff(
        &mut self,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        error: String,
        station: &mut TcpGatewayStationRuntime,
    ) {
        self.adapter = None;
        station.disconnected();
        self.schedule_retry(now_ms, base_delay_ms, maximum_delay_ms, error);
    }

    pub fn queue_frame(
        &mut self,
        generation: u64,
        config_revision: u64,
        frame: &[u8],
    ) -> Result<(), TcpGatewayHostError> {
        self.check_identity(generation, config_revision)?;
        self.adapter.as_mut().ok_or(TcpGatewayHostError::NotRunning)?
            .queue_write(frame).map_err(Into::into)
    }

    pub fn flush(
        &mut self,
        generation: u64,
        config_revision: u64,
    ) -> Result<usize, TcpGatewayHostError> {
        self.check_identity(generation, config_revision)?;
        self.adapter.as_mut().ok_or(TcpGatewayHostError::NotRunning)?
            .flush_writable().map_err(Into::into)
    }

    pub fn stop(
        &mut self,
        generation: u64,
        station: &mut TcpGatewayStationRuntime,
    ) -> Result<(), TcpGatewayHostError> {
        if generation != self.generation {
            return Err(TcpGatewayHostError::StaleGeneration {
                expected: self.generation, actual: generation,
            });
        }
        self.adapter = None;
        station.stop();
        self.phase = TcpGatewayHostPhase::Stopped;
        self.retry_at_ms = None;
        self.last_error = None;
        Ok(())
    }

    fn open(
        config: &TcpGatewayConfig,
        network: &TcpClientNetworkConfig,
    ) -> Result<TcpClientHostAdapter, TcpClientHostIoError> {
        let timeout = Duration::from_millis(network.socket_option_timeout_ms.max(1));
        TcpClientHostAdapter::connect_timeout((config.ip_address.as_str(), config.port), timeout)
    }

    fn check_identity(&self, generation: u64, config_revision: u64) -> Result<(), TcpGatewayHostError> {
        if generation != self.generation {
            return Err(TcpGatewayHostError::StaleGeneration {
                expected: self.generation, actual: generation,
            });
        }
        if config_revision != self.config_revision {
            return Err(TcpGatewayHostError::StaleConfigRevision {
                expected: self.config_revision, actual: config_revision,
            });
        }
        Ok(())
    }

    fn schedule_retry(&mut self, now_ms: u64, base: u64, maximum: u64, error: String) {
        self.attempts = self.attempts.saturating_add(1);
        self.retry_at_ms = Some(now_ms.saturating_add(Self::backoff_delay(self.attempts, base, maximum)));
        self.phase = TcpGatewayHostPhase::Backoff;
        self.last_error = Some(error);
    }

    pub fn backoff_delay(attempt: u32, base_delay_ms: u64, maximum_delay_ms: u64) -> u64 {
        if base_delay_ms == 0 || maximum_delay_ms == 0 { return 0; }
        base_delay_ms.saturating_mul(1_u64 << attempt.saturating_sub(1).min(63))
            .min(maximum_delay_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_retry_backoff_is_bounded() {
        assert_eq!(TcpGatewayHostLifecycle::backoff_delay(1, 100, 500), 100);
        assert_eq!(TcpGatewayHostLifecycle::backoff_delay(3, 100, 500), 400);
        assert_eq!(TcpGatewayHostLifecycle::backoff_delay(4, 100, 500), 500);
    }

    #[test]
    fn gateway_generation_and_revision_are_fenced() {
        let lifecycle = TcpGatewayHostLifecycle {
            generation: 5, config_revision: 9, ..Default::default()
        };
        assert_eq!(
            lifecycle.check_identity(4, 9),
            Err(TcpGatewayHostError::StaleGeneration { expected: 5, actual: 4 })
        );
        assert_eq!(
            lifecycle.check_identity(5, 8),
            Err(TcpGatewayHostError::StaleConfigRevision { expected: 9, actual: 8 })
        );
    }
}

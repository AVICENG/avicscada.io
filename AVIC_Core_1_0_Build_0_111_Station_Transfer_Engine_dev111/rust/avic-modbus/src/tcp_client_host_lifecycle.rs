//! Generation-fenced Host lifecycle for a Niagara Modbus TCP Client.
//!
//! The lifecycle owns the socket adapter and reconnect backoff. The Station
//! owns Modbus transactions, point polling, quality and command completion.
use std::time::Duration;

use crate::profiles::{TcpClientDeviceConfig, TcpClientNetworkConfig};
use crate::discovery::{DiscoveryJob, DiscoveryPhase, DiscoveryProbeStrategy};
use crate::tcp_client_host_adapter::{TcpClientHostAdapter, TcpClientHostIoError, TcpClientSocketRead};
use crate::tcp_client_sessions::{TcpClientConfigChange, TcpClientStationRuntime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpClientLifecyclePhase { Stopped, Connected, Backoff, Faulted }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientLifecycleError {
    StaleGeneration { expected: u64, actual: u64 },
    StaleConfigRevision { expected: u64, actual: u64 },
    NotRunning,
    RetryNotDue { retry_at_ms: u64 },
    Socket(TcpClientHostIoError),
    Station(String),
}
impl From<TcpClientHostIoError> for TcpClientLifecycleError {
    fn from(value: TcpClientHostIoError) -> Self { Self::Socket(value) }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TcpClientHostPumpReport {
    pub received_bytes: usize,
    pub delivered_station_updates: usize,
    pub expired_poll_spans: Vec<usize>,
    pub written_bytes: usize,
    pub pending_transmit_bytes: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TcpClientDiscoverPumpReport {
    pub pump: TcpClientHostPumpReport,
    pub queued_probe: bool,
    pub applied_probes: usize,
    pub completed: bool,
}

#[derive(Debug)]
pub struct TcpClientHostLifecycle {
    adapter: Option<TcpClientHostAdapter>,
    phase: TcpClientLifecyclePhase,
    generation: u64,
    config_revision: u64,
    open_attempts: u32,
    retry_at_ms: Option<u64>,
    last_error: Option<String>,
}
impl Default for TcpClientHostLifecycle {
    fn default() -> Self {
        Self {
            adapter: None, phase: TcpClientLifecyclePhase::Stopped,
            generation: 0, config_revision: 0, open_attempts: 0,
            retry_at_ms: None, last_error: None,
        }
    }
}
impl TcpClientHostLifecycle {
    pub fn phase(&self) -> TcpClientLifecyclePhase { self.phase }
    pub fn generation(&self) -> u64 { self.generation }
    pub fn config_revision(&self) -> u64 { self.config_revision }
    pub fn retry_at_ms(&self) -> Option<u64> { self.retry_at_ms }
    pub fn last_error(&self) -> Option<&str> { self.last_error.as_deref() }
    pub fn adapter(&self) -> Option<&TcpClientHostAdapter> { self.adapter.as_ref() }
    pub fn adapter_mut(&mut self) -> Option<&mut TcpClientHostAdapter> { self.adapter.as_mut() }

    pub fn activate(
        &mut self,
        generation: u64,
        config_revision: u64,
        config: &TcpClientDeviceConfig,
        network: &TcpClientNetworkConfig,
        station: &mut TcpClientStationRuntime,
    ) -> Result<(), TcpClientLifecycleError> {
        self.adapter = None;
        self.phase = TcpClientLifecyclePhase::Stopped;
        self.generation = generation;
        self.config_revision = config_revision;
        self.open_attempts = 0;
        self.retry_at_ms = None;
        self.last_error = None;
        station.begin_connect(true).map_err(|e| TcpClientLifecycleError::Station(format!("{e:?}")))?;
        match Self::open(config, network) {
            Ok(adapter) => {
                self.adapter = Some(adapter);
                station.connected();
                self.phase = TcpClientLifecyclePhase::Connected;
                Ok(())
            }
            Err(error) => {
                station.connect_failed(format!("{error:?}"));
                self.phase = TcpClientLifecyclePhase::Backoff;
                self.open_attempts = 1;
                // First retry is immediately eligible; subsequent failures use
                // the bounded exponential schedule in retry().
                self.retry_at_ms = Some(0);
                self.last_error = Some(format!("{error:?}"));
                Err(error.into())
            }
        }
    }

    pub fn apply_config_change(
        &mut self,
        generation: u64,
        config_revision: u64,
        config: &TcpClientDeviceConfig,
        network: &TcpClientNetworkConfig,
        station: &mut TcpClientStationRuntime,
    ) -> Result<TcpClientConfigChange, TcpClientLifecycleError> {
        self.check_identity(generation, config_revision)?;
        let change = station.apply_device_config_change(config, network);
        if matches!(change, TcpClientConfigChange::ReconnectRequired { .. }) {
            self.adapter = None;
            self.phase = TcpClientLifecyclePhase::Backoff;
            self.retry_at_ms = Some(0);
        }
        Ok(change)
    }

    pub fn retry(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        config: &TcpClientDeviceConfig,
        network: &TcpClientNetworkConfig,
        station: &mut TcpClientStationRuntime,
    ) -> Result<(), TcpClientLifecycleError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != TcpClientLifecyclePhase::Backoff
            && self.phase != TcpClientLifecyclePhase::Faulted {
            return Err(TcpClientLifecycleError::NotRunning);
        }
        let retry_at = self.retry_at_ms.unwrap_or(u64::MAX);
        if now_ms < retry_at { return Err(TcpClientLifecycleError::RetryNotDue { retry_at_ms: retry_at }); }
        station.begin_connect(true).map_err(|e| TcpClientLifecycleError::Station(format!("{e:?}")))?;
        match Self::open(config, network) {
            Ok(adapter) => {
                self.adapter = Some(adapter);
                station.connected();
                self.phase = TcpClientLifecyclePhase::Connected;
                self.open_attempts = 0;
                self.retry_at_ms = None;
                self.last_error = None;
                Ok(())
            }
            Err(error) => {
                station.connect_failed(format!("{error:?}"));
                self.open_attempts = self.open_attempts.saturating_add(1);
                let delay = Self::backoff_delay(self.open_attempts, base_delay_ms, maximum_delay_ms);
                self.retry_at_ms = Some(now_ms.saturating_add(delay));
                self.phase = TcpClientLifecyclePhase::Backoff;
                self.last_error = Some(format!("{error:?}"));
                Err(error.into())
            }
        }
    }

    /// Pump one socket read into the Station's single MBAP/session path.
    pub fn pump_read(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        station: &mut TcpClientStationRuntime,
    ) -> Result<Option<usize>, TcpClientLifecycleError> {
        self.check_identity(generation, config_revision)?;
        let read = self.adapter.as_mut()
            .ok_or(TcpClientLifecycleError::NotRunning)?
            .read_ready();
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                self.adapter = None;
                station.disconnected();
                self.open_attempts = self.open_attempts.saturating_add(1);
                let delay = Self::backoff_delay(self.open_attempts, base_delay_ms, maximum_delay_ms);
                self.retry_at_ms = Some(now_ms.saturating_add(delay));
                self.phase = TcpClientLifecyclePhase::Backoff;
                self.last_error = Some(format!("{error:?}"));
                return Err(error.into());
            }
        };
        match read {
            TcpClientSocketRead::Data(bytes) => station.receive_at(&bytes, now_ms)
                .map(Some).map_err(|e| TcpClientLifecycleError::Station(format!("{e:?}"))),
            TcpClientSocketRead::WouldBlock => Ok(None),
            TcpClientSocketRead::Closed => {
                self.adapter = None;
                station.disconnected();
                self.open_attempts = self.open_attempts.saturating_add(1);
                let delay = Self::backoff_delay(self.open_attempts, base_delay_ms, maximum_delay_ms);
                self.retry_at_ms = Some(now_ms.saturating_add(delay));
                self.phase = TcpClientLifecyclePhase::Backoff;
                self.last_error = Some("remote TCP peer closed the connection".to_owned());
                Ok(None)
            }
        }
    }

    /// One complete Niagara TCP client service cycle: bounded socket read,
    /// Station MBAP decode/correlation and point fan-out, request timeout
    /// retirement, then one bounded partial-write flush. Reconnect remains
    /// owned by this generation-fenced lifecycle.
    pub fn pump_station(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        request_timeout_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        station: &mut TcpClientStationRuntime,
    ) -> Result<TcpClientHostPumpReport, TcpClientLifecycleError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != TcpClientLifecyclePhase::Connected {
            return Err(TcpClientLifecycleError::NotRunning);
        }

        let read = self.adapter.as_mut()
            .ok_or(TcpClientLifecycleError::NotRunning)?
            .read_ready();
        let mut report = TcpClientHostPumpReport::default();
        match read {
            Err(error) => {
                self.enter_backoff(now_ms, base_delay_ms, maximum_delay_ms, format!("{error:?}"), station);
                return Err(error.into());
            }
            Ok(TcpClientSocketRead::Closed) => {
                self.enter_backoff(
                    now_ms, base_delay_ms, maximum_delay_ms,
                    "remote TCP peer closed the connection".to_owned(), station,
                );
                return Ok(report);
            }
            Ok(TcpClientSocketRead::WouldBlock) => {}
            Ok(TcpClientSocketRead::Data(bytes)) => {
                report.received_bytes = bytes.len();
                report.delivered_station_updates = station.receive_at(&bytes, now_ms)
                    .map_err(|error| TcpClientLifecycleError::Station(format!("{error:?}")))?;
            }
        }

        report.expired_poll_spans = station.expire_timeouts(now_ms, request_timeout_ms)
            .map_err(|error| TcpClientLifecycleError::Station(format!("{error:?}")))?;

        if let Some(requests) = station.schedule_due_proxy_poll(now_ms)
            .map_err(|error| TcpClientLifecycleError::Station(format!("{error:?}")))? {
            let adapter = self.adapter.as_mut().ok_or(TcpClientLifecycleError::NotRunning)?;
            for (_, frame) in requests {
                adapter.queue_write(&frame)?;
            }
        }

        let flush = self.adapter.as_mut()
            .ok_or(TcpClientLifecycleError::NotRunning)?
            .flush_writable();
        match flush {
            Ok(written) => report.written_bytes = written,
            Err(error) => {
                self.enter_backoff(now_ms, base_delay_ms, maximum_delay_ms, format!("{error:?}"), station);
                return Err(error.into());
            }
        }
        report.pending_transmit_bytes = self.adapter.as_ref()
            .map(|adapter| adapter.queued_write_bytes()).unwrap_or(0);
        Ok(report)
    }

    /// Drive one complete Host-owned Niagara Discover iteration:
    /// apply prior completions, lease/queue the next configured probe, pump
    /// MBAP I/O and timeouts, then apply the resulting response/no-response.
    /// The caller repeats this method until the completed flag becomes true.
    pub fn service_discovery(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        request_timeout_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        station: &mut TcpClientStationRuntime,
        job: &mut DiscoveryJob,
        strategy: &DiscoveryProbeStrategy,
    ) -> Result<TcpClientDiscoverPumpReport, TcpClientLifecycleError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != TcpClientLifecyclePhase::Connected {
            return Err(TcpClientLifecycleError::NotRunning);
        }
        if job.phase() == DiscoveryPhase::Queued {
            job.start().map_err(|error| TcpClientLifecycleError::Station(format!("{error:?}")))?;
        }
        let mut report = TcpClientDiscoverPumpReport::default();
        report.applied_probes += station.apply_discovery_completions(job)
            .map_err(|error| TcpClientLifecycleError::Station(format!("{error:?}")))?;

        if job.in_flight_unit_id().is_none() {
            if let Some((transaction_id, frame)) = station.queue_discovery_probe(job, strategy, now_ms)
                .map_err(|error| TcpClientLifecycleError::Station(format!("{error:?}")))? {
                let unit_id = job.in_flight_unit_id().ok_or_else(||
                    TcpClientLifecycleError::Station("Discover probe lease disappeared before TX".to_owned())
                )?;
                if let Err(error) = self.adapter.as_mut()
                    .ok_or(TcpClientLifecycleError::NotRunning)?
                    .queue_write(&frame)
                {
                    station.cancel_discovery_probe(transaction_id, unit_id, job)
                        .map_err(|cancel| TcpClientLifecycleError::Station(format!("{cancel:?}")))?;
                    return Err(error.into());
                }
                report.queued_probe = true;
            } else if job.scan_exhausted() {
                job.complete().map_err(|error| TcpClientLifecycleError::Station(format!("{error:?}")))?;
                report.completed = true;
                return Ok(report);
            }
        }

        report.pump = self.pump_station(
            generation, config_revision, now_ms, request_timeout_ms,
            base_delay_ms, maximum_delay_ms, station,
        )?;
        report.applied_probes += station.apply_discovery_completions(job)
            .map_err(|error| TcpClientLifecycleError::Station(format!("{error:?}")))?;
        if job.scan_exhausted() {
            job.complete().map_err(|error| TcpClientLifecycleError::Station(format!("{error:?}")))?;
            report.completed = true;
        }
        Ok(report)
    }

    fn enter_backoff(
        &mut self,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        error: String,
        station: &mut TcpClientStationRuntime,
    ) {
        self.adapter = None;
        station.disconnected();
        self.open_attempts = self.open_attempts.saturating_add(1);
        let delay = Self::backoff_delay(self.open_attempts, base_delay_ms, maximum_delay_ms);
        self.retry_at_ms = Some(now_ms.saturating_add(delay));
        self.phase = TcpClientLifecyclePhase::Backoff;
        self.last_error = Some(error);
    }

    pub fn queue_frame(
        &mut self,
        generation: u64,
        config_revision: u64,
        frame: &[u8],
    ) -> Result<(), TcpClientLifecycleError> {
        self.check_identity(generation, config_revision)?;
        self.adapter.as_mut().ok_or(TcpClientLifecycleError::NotRunning)?
            .queue_write(frame).map_err(Into::into)
    }

    pub fn flush(
        &mut self,
        generation: u64,
        config_revision: u64,
    ) -> Result<usize, TcpClientLifecycleError> {
        self.check_identity(generation, config_revision)?;
        self.adapter.as_mut().ok_or(TcpClientLifecycleError::NotRunning)?
            .flush_writable().map_err(Into::into)
    }

    pub fn stop(
        &mut self,
        generation: u64,
        station: &mut TcpClientStationRuntime,
    ) -> Result<(), TcpClientLifecycleError> {
        if generation != self.generation {
            return Err(TcpClientLifecycleError::StaleGeneration {
                expected: self.generation, actual: generation,
            });
        }
        self.adapter = None;
        station.stop();
        self.phase = TcpClientLifecyclePhase::Stopped;
        self.retry_at_ms = None;
        self.last_error = None;
        Ok(())
    }

    fn open(
        config: &TcpClientDeviceConfig,
        network: &TcpClientNetworkConfig,
    ) -> Result<TcpClientHostAdapter, TcpClientHostIoError> {
        let timeout = Duration::from_millis(network.socket_option_timeout_ms.max(1));
        TcpClientHostAdapter::connect_timeout((config.ip_address.as_str(), config.port), timeout)
    }

    fn check_identity(&self, generation: u64, config_revision: u64) -> Result<(), TcpClientLifecycleError> {
        if generation != self.generation {
            return Err(TcpClientLifecycleError::StaleGeneration { expected: self.generation, actual: generation });
        }
        if config_revision != self.config_revision {
            return Err(TcpClientLifecycleError::StaleConfigRevision { expected: self.config_revision, actual: config_revision });
        }
        Ok(())
    }

    pub fn backoff_delay(attempt: u32, base_delay_ms: u64, maximum_delay_ms: u64) -> u64 {
        if base_delay_ms == 0 || maximum_delay_ms == 0 { return 0; }
        let shift = attempt.saturating_sub(1).min(63);
        base_delay_ms.saturating_mul(1_u64 << shift).min(maximum_delay_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_backoff_is_bounded_and_saturating() {
        assert_eq!(TcpClientHostLifecycle::backoff_delay(1, 100, 500), 100);
        assert_eq!(TcpClientHostLifecycle::backoff_delay(3, 100, 500), 400);
        assert_eq!(TcpClientHostLifecycle::backoff_delay(4, 100, 500), 500);
    }

    #[test]
    fn stale_generation_and_config_revision_are_rejected() {
        let lifecycle = TcpClientHostLifecycle { generation: 8, config_revision: 3, ..Default::default() };
        assert_eq!(lifecycle.check_identity(7, 3), Err(TcpClientLifecycleError::StaleGeneration { expected: 8, actual: 7 }));
        assert_eq!(lifecycle.check_identity(8, 2), Err(TcpClientLifecycleError::StaleConfigRevision { expected: 3, actual: 2 }));
    }
    #[test]
    fn host_service_discovery_drives_tcp_learn_to_completion() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use crate::profiles::{TcpClientDeviceConfig, TcpClientNetworkConfig};
        use crate::discovery::{DiscoveryJob, DiscoveryProbeStrategy, DiscoveryRequest};

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        config.port = port;
        let network = TcpClientNetworkConfig::default();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &network, 4096, 3,
            crate::station_bridge::StationModbusBridge::new(&[]).unwrap(),
        );
        let mut host = TcpClientHostLifecycle::default();
        host.activate(71, 2, &config, &network, &mut station).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_nonblocking(false).unwrap();

        let mut job = DiscoveryJob::new(DiscoveryRequest {
            first_unit_id: 7, last_unit_id: 7, page_size: 1,
        }).unwrap();
        let strategy = DiscoveryProbeStrategy {
            probe_id: "host-fc03-register-zero".into(),
            function_code: 3, start_address: 0, quantity: 1,
        };
        let queued = host.service_discovery(
            71, 2, 10, 1000, 100, 1000, &mut station, &mut job, &strategy,
        ).unwrap();
        assert!(queued.queued_probe);
        assert!(!queued.completed);

        let mut request = [0u8; 12];
        peer.read_exact(&mut request).unwrap();
        assert_eq!(request[6], 7);
        assert_eq!(request[7], 3);
        let response = [request[0], request[1], 0, 0, 0, 5, 7, 3, 2, 0x12, 0x34];
        peer.write_all(&response).unwrap();

        let completed = host.service_discovery(
            71, 2, 20, 1000, 100, 1000, &mut station, &mut job, &strategy,
        ).unwrap();
        assert!(completed.completed);
        assert_eq!(completed.applied_probes, 1);
        assert_eq!(job.phase(), DiscoveryPhase::Completed);
        assert_eq!(job.discovered_count(), 1);
        assert_eq!(job.attempted_count(), 1);
        host.stop(71, &mut station).unwrap();
    }

    #[test]
    fn integrated_station_pump_runs_read_timeout_and_flush_cycle() {
        use std::net::TcpListener;
        use crate::profiles::{TcpClientDeviceConfig, TcpClientNetworkConfig};

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut config = TcpClientDeviceConfig::default();
        config.ip_address = "127.0.0.1".to_owned();
        config.port = port;
        let network = TcpClientNetworkConfig::default();
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut station = TcpClientStationRuntime::from_config(
            &config, &network, 4096, 3, bridge,
        );
        let mut host = TcpClientHostLifecycle::default();
        host.activate(41, 5, &config, &network, &mut station).unwrap();
        let (_peer, _) = listener.accept().unwrap();

        let report = host.pump_station(
            41, 5, 10, 1000, 100, 1000, &mut station,
        ).unwrap();
        assert_eq!(report, TcpClientHostPumpReport::default());
        assert_eq!(host.phase(), TcpClientLifecyclePhase::Connected);
        host.stop(41, &mut station).unwrap();
        assert_eq!(host.phase(), TcpClientLifecyclePhase::Stopped);
    }

}

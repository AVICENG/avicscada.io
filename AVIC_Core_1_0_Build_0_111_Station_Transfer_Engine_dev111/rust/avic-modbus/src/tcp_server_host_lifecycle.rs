//! Generation-fenced Host lifecycle for the Niagara Modbus TCP Slave listener.
//! The Host owns the OS listener and accepted sockets; Station owns MBAP
//! sessions, Unit-ID routing, server memory and command admission.
use std::net::SocketAddr;

use crate::{
    profiles::TcpSlaveNetworkConfig,
    tcp_server_host_adapter::{TcpServerHostAdapter, TcpServerHostIoError, TcpServerHostPumpError, TcpServerHostPumpReport},
    tcp_server_sessions::{TcpServerNetworkChange, TcpServerStationRuntime},
    station_bridge::StationCommandAdmission,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpServerHostPhase { Stopped, Listening, Backoff, Faulted }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpServerHostLifecycleError {
    NotRunning,
    RetryNotDue { retry_at_ms: u64 },
    StaleGeneration { expected: u64, actual: u64 },
    StaleConfigRevision { expected: u64, actual: u64 },
    InvalidConfigRevision { current: u64, next: u64 },
    Station(String),
    Io(TcpServerHostIoError),
    Pump(TcpServerHostPumpError),
}
impl From<TcpServerHostIoError> for TcpServerHostLifecycleError {
    fn from(value: TcpServerHostIoError) -> Self { Self::Io(value) }
}

#[derive(Debug)]
pub struct TcpServerHostLifecycle {
    adapter: Option<TcpServerHostAdapter>,
    phase: TcpServerHostPhase,
    generation: u64,
    config_revision: u64,
    attempts: u32,
    retry_at_ms: Option<u64>,
    last_error: Option<String>,
}
impl Default for TcpServerHostLifecycle {
    fn default() -> Self {
        Self { adapter: None, phase: TcpServerHostPhase::Stopped, generation: 0,
            config_revision: 0, attempts: 0, retry_at_ms: None, last_error: None }
    }
}
impl TcpServerHostLifecycle {
    pub fn phase(&self) -> TcpServerHostPhase { self.phase }
    pub fn generation(&self) -> u64 { self.generation }
    pub fn config_revision(&self) -> u64 { self.config_revision }
    pub fn retry_at_ms(&self) -> Option<u64> { self.retry_at_ms }
    pub fn last_error(&self) -> Option<&str> { self.last_error.as_deref() }
    pub fn local_addr(&self) -> Result<SocketAddr, TcpServerHostLifecycleError> {
        self.adapter.as_ref().ok_or(TcpServerHostLifecycleError::NotRunning)?
            .local_addr().map_err(Into::into)
    }

    /// Open the listener first, then publish Listening to Station. Bind failure
    /// never leaves Station reporting an active TCP Slave network.
    pub fn activate(
        &mut self,
        generation: u64,
        config_revision: u64,
        enabled: bool,
        base_down: bool,
        base_fault: bool,
        config: &TcpSlaveNetworkConfig,
        station: &mut TcpServerStationRuntime,
    ) -> Result<(), TcpServerHostLifecycleError> {
        self.adapter = None;
        self.phase = TcpServerHostPhase::Stopped;
        self.generation = generation;
        self.config_revision = config_revision;
        self.attempts = 0;
        self.retry_at_ms = None;
        self.last_error = None;
        if !enabled || base_down || base_fault {
            let _ = station.begin_start(enabled, base_down, base_fault);
            return Ok(());
        }
        station.begin_start(true, false, false)
            .map_err(|error| TcpServerHostLifecycleError::Station(format!("{error:?}")))?;
        match Self::bind(config) {
            Ok(adapter) => {
                station.listener_opened()
                    .map_err(|error| TcpServerHostLifecycleError::Station(format!("{error:?}")))?;
                self.adapter = Some(adapter);
                self.phase = TcpServerHostPhase::Listening;
                Ok(())
            }
            Err(error) => {
                station.listener_failed(format!("{error:?}"));
                self.phase = TcpServerHostPhase::Backoff;
                self.attempts = 1;
                self.retry_at_ms = Some(0);
                self.last_error = Some(format!("{error:?}"));
                Err(error.into())
            }
        }
    }

    pub fn retry(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        config: &TcpSlaveNetworkConfig,
        station: &mut TcpServerStationRuntime,
    ) -> Result<(), TcpServerHostLifecycleError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != TcpServerHostPhase::Backoff && self.phase != TcpServerHostPhase::Faulted {
            return Err(TcpServerHostLifecycleError::NotRunning);
        }
        let retry_at = self.retry_at_ms.unwrap_or(u64::MAX);
        if now_ms < retry_at { return Err(TcpServerHostLifecycleError::RetryNotDue { retry_at_ms: retry_at }); }
        station.begin_start(true, false, false)
            .map_err(|error| TcpServerHostLifecycleError::Station(format!("{error:?}")))?;
        match Self::bind(config) {
            Ok(adapter) => {
                station.listener_opened()
                    .map_err(|error| TcpServerHostLifecycleError::Station(format!("{error:?}")))?;
                self.adapter = Some(adapter);
                self.phase = TcpServerHostPhase::Listening;
                self.attempts = 0;
                self.retry_at_ms = None;
                self.last_error = None;
                Ok(())
            }
            Err(error) => {
                station.listener_failed(format!("{error:?}"));
                self.attempts = self.attempts.saturating_add(1);
                self.retry_at_ms = Some(now_ms.saturating_add(Self::backoff_delay(self.attempts, base_delay_ms, maximum_delay_ms)));
                self.phase = TcpServerHostPhase::Backoff;
                self.last_error = Some(format!("{error:?}"));
                Err(error.into())
            }
        }
    }

    /// Port Niagara changed(): listener-affecting edits retire the old OS
    /// listener and all peers before the caller retries with the new profile.
    pub fn apply_network_change(
        &mut self,
        generation: u64,
        current_revision: u64,
        next_revision: u64,
        now_ms: u64,
        config: &TcpSlaveNetworkConfig,
        station: &mut TcpServerStationRuntime,
    ) -> Result<TcpServerNetworkChange, TcpServerHostLifecycleError> {
        self.check_identity(generation, current_revision)?;
        if next_revision <= current_revision {
            return Err(TcpServerHostLifecycleError::InvalidConfigRevision { current: current_revision, next: next_revision });
        }
        let change = station.apply_network_property_change(config);
        self.config_revision = next_revision;
        if let TcpServerNetworkChange::RestartListener { .. } = change {
            self.adapter = None;
            self.phase = TcpServerHostPhase::Backoff;
            self.retry_at_ms = Some(now_ms);
            self.attempts = 0;
        }
        Ok(change)
    }

    /// One bounded accept/read/dispatch/write/idle-expiry cycle. Station
    /// admission failures are surfaced; listener I/O failures retire the
    /// listener and schedule recovery without leaving stale peer sessions.
    pub fn pump(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        station: &mut TcpServerStationRuntime,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<TcpServerHostPumpReport, TcpServerHostLifecycleError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != TcpServerHostPhase::Listening {
            return Err(TcpServerHostLifecycleError::NotRunning);
        }
        let result = self.adapter.as_mut().ok_or(TcpServerHostLifecycleError::NotRunning)?
            .pump_station(station, admission, now_ms);
        if let Err(TcpServerHostPumpError::Io(
            error @ (TcpServerHostIoError::Accept(_) | TcpServerHostIoError::SetNonblocking(_))
        )) = &result {
            self.adapter = None;
            station.listener_failed(format!("{error:?}"));
            self.schedule_retry(now_ms, base_delay_ms, maximum_delay_ms, format!("{error:?}"));
        }
        result.map_err(TcpServerHostLifecycleError::Pump)
    }

    pub fn stop(
        &mut self,
        generation: u64,
        station: &mut TcpServerStationRuntime,
    ) -> Result<Vec<u64>, TcpServerHostLifecycleError> {
        if generation != self.generation {
            return Err(TcpServerHostLifecycleError::StaleGeneration { expected: self.generation, actual: generation });
        }
        let mut closed = station.stop();
        if let Some(adapter) = self.adapter.as_mut() {
            for id in adapter.shutdown() { if !closed.contains(&id) { closed.push(id); } }
        }
        self.adapter = None;
        self.phase = TcpServerHostPhase::Stopped;
        self.retry_at_ms = None;
        self.last_error = None;
        Ok(closed)
    }

    fn bind(config: &TcpSlaveNetworkConfig) -> Result<TcpServerHostAdapter, TcpServerHostIoError> {
        TcpServerHostAdapter::bind(("0.0.0.0", config.port), usize::from(config.maximum_connections))
    }
    fn check_identity(&self, generation: u64, revision: u64) -> Result<(), TcpServerHostLifecycleError> {
        if generation != self.generation {
            return Err(TcpServerHostLifecycleError::StaleGeneration { expected: self.generation, actual: generation });
        }
        if revision != self.config_revision {
            return Err(TcpServerHostLifecycleError::StaleConfigRevision { expected: self.config_revision, actual: revision });
        }
        Ok(())
    }
    fn schedule_retry(&mut self, now_ms: u64, base: u64, maximum: u64, error: String) {
        self.attempts = self.attempts.saturating_add(1);
        self.retry_at_ms = Some(now_ms.saturating_add(Self::backoff_delay(self.attempts, base, maximum)));
        self.phase = TcpServerHostPhase::Backoff;
        self.last_error = Some(error);
    }
    pub fn backoff_delay(attempt: u32, base: u64, maximum: u64) -> u64 {
        if base == 0 || maximum == 0 { return 0; }
        base.saturating_mul(1_u64 << attempt.saturating_sub(1).min(63)).min(maximum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listener_activation_uses_real_ephemeral_bind_and_station_state() {
        let reservation = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let available_port = reservation.local_addr().unwrap().port();
        drop(reservation);
        let mut config = TcpSlaveNetworkConfig::default();
        config.port = available_port;
        let mut station = TcpServerStationRuntime::from_config(&config);
        let mut host = TcpServerHostLifecycle::default();
        host.activate(7, 2, true, false, false, &config, &mut station).unwrap();
        assert_eq!(host.phase(), TcpServerHostPhase::Listening);
        assert_eq!(host.local_addr().unwrap().port(), available_port);
        assert_eq!(station.phase(), crate::tcp_server_runtime::TcpServerPhase::Listening);
        host.stop(7, &mut station).unwrap();
        assert_eq!(host.phase(), TcpServerHostPhase::Stopped);
        assert_eq!(station.current_connections(), 0);
    }

    struct AllowCommands;
    impl StationCommandAdmission for AllowCommands {
        fn admit_and_execute(&mut self, _station_point_id: u64, _value: &[u8]) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn idle_socket_timeout_closes_host_peer_and_station_session_together() {
        let reservation = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let available_port = reservation.local_addr().unwrap().port();
        drop(reservation);

        let mut config = TcpSlaveNetworkConfig::default();
        config.port = available_port;
        config.socket_timeout_ms = 10;
        config.maximum_connections = 2;

        let mut station = TcpServerStationRuntime::from_config(&config);
        let mut host = TcpServerHostLifecycle::default();
        host.activate(11, 3, true, false, false, &config, &mut station).unwrap();
        let _client = std::net::TcpStream::connect(("127.0.0.1", available_port)).unwrap();
        let mut admission = AllowCommands;

        let accepted = host.pump(11, 3, 0, 10, 100, &mut station, &mut admission).unwrap();
        assert_eq!(accepted.accepted_connections, 1);
        assert_eq!(station.current_connections(), 1);

        let expired = host.pump(11, 3, 10, 10, 100, &mut station, &mut admission).unwrap();
        assert_eq!(expired.closed_connections, 1);
        assert_eq!(station.current_connections(), 0);
        assert_eq!(station.active_sessions(), 0);
        host.stop(11, &mut station).unwrap();
    }

    #[test]
    fn tcp_slave_accept_path_obeys_configured_connection_limit() {
        let reservation = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let available_port = reservation.local_addr().unwrap().port();
        drop(reservation);

        let mut config = TcpSlaveNetworkConfig::default();
        config.port = available_port;
        config.socket_timeout_ms = 0;
        config.maximum_connections = 1;

        let mut station = TcpServerStationRuntime::from_config(&config);
        let mut host = TcpServerHostLifecycle::default();
        host.activate(12, 4, true, false, false, &config, &mut station).unwrap();
        let _first = std::net::TcpStream::connect(("127.0.0.1", available_port)).unwrap();
        let _second = std::net::TcpStream::connect(("127.0.0.1", available_port)).unwrap();
        let mut admission = AllowCommands;

        let report = host.pump(12, 4, 0, 10, 100, &mut station, &mut admission).unwrap();
        assert_eq!(report.accepted_connections, 1);
        assert_eq!(station.current_connections(), 1);
        assert_eq!(station.active_sessions(), 1);
        host.stop(12, &mut station).unwrap();
    }

    #[test]
    fn lifecycle_backoff_is_bounded_and_generation_fenced() {
        assert_eq!(TcpServerHostLifecycle::backoff_delay(1, 100, 500), 100);
        assert_eq!(TcpServerHostLifecycle::backoff_delay(3, 100, 500), 400);
        let host = TcpServerHostLifecycle { generation: 9, config_revision: 4, ..Default::default() };
        assert_eq!(host.check_identity(8, 4), Err(TcpServerHostLifecycleError::StaleGeneration { expected: 9, actual: 8 }));
        assert_eq!(host.check_identity(9, 3), Err(TcpServerHostLifecycleError::StaleConfigRevision { expected: 4, actual: 3 }));
    }
}

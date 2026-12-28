//! Generation-fenced lifecycle for a Host-opened Modbus serial port.
//!
//! The OS-specific opener remains in the Rust Host (where COM/tty permissions,
//! exclusive handles and RS-485 control live). This supervisor owns the
//! Station-facing adapter lifetime, retry schedule and generation fencing.
//! It never creates a second protocol stack or shares a physical port.
use std::io::{Read, Write};

use crate::serial_host_adapter::SerialHostAdapter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialPortLifecyclePhase {
    Stopped,
    Open,
    Backoff,
    Faulted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialPortLifecycleError<E> {
    NotRunning,
    RetryNotDue { retry_at_ms: u64 },
    StaleGeneration { expected: u64, actual: u64 },
    StaleConfigRevision { expected: u64, actual: u64 },
    Open(E),
}

#[derive(Debug)]
pub struct SerialPortLifecycle<P> {
    adapter: Option<SerialHostAdapter<P>>,
    phase: SerialPortLifecyclePhase,
    generation: u64,
    config_revision: u64,
    open_attempts: u32,
    retry_at_ms: Option<u64>,
    last_error: Option<String>,
}

impl<P: Read + Write> Default for SerialPortLifecycle<P> {
    fn default() -> Self {
        Self {
            adapter: None,
            phase: SerialPortLifecyclePhase::Stopped,
            generation: 0,
            config_revision: 0,
            open_attempts: 0,
            retry_at_ms: None,
            last_error: None,
        }
    }
}

/// Error returned by a lifecycle-owned Station pump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialPortPumpError {
    Lifecycle(SerialPortLifecycleError<std::convert::Infallible>),
    Adapter(crate::serial_host_adapter::SerialHostAdapterError),
}
impl From<SerialPortLifecycleError<std::convert::Infallible>> for SerialPortPumpError {
    fn from(value: SerialPortLifecycleError<std::convert::Infallible>) -> Self { Self::Lifecycle(value) }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SerialDiscoverPumpReport {
    pub pump: crate::serial_host_adapter::SerialHostPumpReport,
    pub queued_probe: bool,
    pub applied_probes: usize,
    pub completed: bool,
}

impl<P: Read + Write> SerialPortLifecycle<P> {
    pub fn phase(&self) -> SerialPortLifecyclePhase { self.phase }
    pub fn generation(&self) -> u64 { self.generation }
    pub fn config_revision(&self) -> u64 { self.config_revision }
    pub fn open_attempts(&self) -> u32 { self.open_attempts }
    pub fn retry_at_ms(&self) -> Option<u64> { self.retry_at_ms }
    pub fn last_error(&self) -> Option<&str> { self.last_error.as_deref() }
    pub fn adapter(&self) -> Option<&SerialHostAdapter<P>> { self.adapter.as_ref() }
    pub fn adapter_mut(&mut self) -> Option<&mut SerialHostAdapter<P>> { self.adapter.as_mut() }

    /// Run one bounded RTU/ASCII client cycle under the active port generation.
    /// A physical I/O failure releases the handle and schedules recovery; Station
    /// protocol/command errors are returned without silently resetting the port.
    pub fn pump_client(
        &mut self,
        generation: u64,
        config_revision: u64,
        station: &mut crate::serial_client_sessions::AsyncSerialClientStationRuntime,
        now_ms: u64,
        request_timeout_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
    ) -> Result<crate::serial_host_adapter::SerialHostPumpReport, SerialPortPumpError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != SerialPortLifecyclePhase::Open {
            return Err(SerialPortPumpError::Lifecycle(SerialPortLifecycleError::NotRunning));
        }
        let result = self.adapter.as_mut()
            .ok_or(SerialPortPumpError::Lifecycle(SerialPortLifecycleError::NotRunning))?
            .pump_client(station, now_ms, request_timeout_ms);
        if let Err(crate::serial_host_adapter::SerialHostAdapterError::Io(message)) = &result {
            self.record_io_failure(
                generation, config_revision, now_ms, message.clone(),
                base_delay_ms, maximum_delay_ms,
            )?;
        }
        result.map_err(SerialPortPumpError::Adapter)
    }

    /// Run one bounded RTU/ASCII slave cycle. All decoded writes still pass
    /// through StationCommandAdmission inside SerialServerStationRuntime.
    pub fn pump_server(
        &mut self,
        generation: u64,
        config_revision: u64,
        station: &mut crate::serial_server_runtime::SerialServerStationRuntime,
        admission: &mut impl crate::station_bridge::StationCommandAdmission,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
    ) -> Result<crate::serial_host_adapter::SerialHostPumpReport, SerialPortPumpError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != SerialPortLifecyclePhase::Open {
            return Err(SerialPortPumpError::Lifecycle(SerialPortLifecycleError::NotRunning));
        }
        let result = self.adapter.as_mut()
            .ok_or(SerialPortPumpError::Lifecycle(SerialPortLifecycleError::NotRunning))?
            .pump_server(station, admission, now_ms);
        if let Err(crate::serial_host_adapter::SerialHostAdapterError::Io(message)) = &result {
            self.record_io_failure(
                generation, config_revision, now_ms, message.clone(),
                base_delay_ms, maximum_delay_ms,
            )?;
        }
        result.map_err(SerialPortPumpError::Adapter)
    }

    /// Drive one complete Host-owned Niagara Discover iteration over the
    /// single physical RTU/ASCII lane. It never queues a second request while
    /// a prior TX frame is still draining from the Host adapter.
    pub fn service_discovery(
        &mut self,
        generation: u64,
        config_revision: u64,
        station: &mut crate::serial_client_sessions::AsyncSerialClientStationRuntime,
        job: &mut crate::discovery::DiscoveryJob,
        strategy: &crate::discovery::DiscoveryProbeStrategy,
        now_ms: u64,
        request_timeout_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
    ) -> Result<SerialDiscoverPumpReport, SerialPortPumpError> {
        self.check_identity(generation, config_revision)?;
        if self.phase != SerialPortLifecyclePhase::Open {
            return Err(SerialPortPumpError::Lifecycle(SerialPortLifecycleError::NotRunning));
        }
        if job.phase() == crate::discovery::DiscoveryPhase::Queued {
            job.start().map_err(|error| SerialPortPumpError::Adapter(
                crate::serial_host_adapter::SerialHostAdapterError::Client(
                    crate::serial_client_sessions::SerialClientStationError::Discovery(error)
                )
            ))?;
        }
        let mut report = SerialDiscoverPumpReport::default();
        report.applied_probes += station.apply_discovery_completions(job)
            .map_err(|error| SerialPortPumpError::Adapter(
                crate::serial_host_adapter::SerialHostAdapterError::Client(
                    crate::serial_client_sessions::SerialClientStationError::Discovery(error)
                )
            ))?;

        let adapter = self.adapter.as_mut()
            .ok_or(SerialPortPumpError::Lifecycle(SerialPortLifecycleError::NotRunning))?;
        if job.in_flight_unit_id().is_none() && adapter.pending_transmit_bytes() == 0 {
            if let Some(frame) = station.queue_discovery_probe(job, strategy, now_ms)
                .map_err(|error| SerialPortPumpError::Adapter(
                    crate::serial_host_adapter::SerialHostAdapterError::Client(error)
                ))? {
                // A Discover read request is bounded by the Modbus ADU limit;
                // with an empty Host queue it fits the configured 4 KiB cap.
                adapter.enqueue_frame(&frame).map_err(SerialPortPumpError::Adapter)?;
                report.queued_probe = true;
            }
        }

        report.pump = self.pump_client(
            generation, config_revision, station, now_ms,
            request_timeout_ms, base_delay_ms, maximum_delay_ms,
        )?;
        report.applied_probes += station.apply_discovery_completions(job)
            .map_err(|error| SerialPortPumpError::Adapter(
                crate::serial_host_adapter::SerialHostAdapterError::Client(
                    crate::serial_client_sessions::SerialClientStationError::Discovery(error)
                )
            ))?;
        if job.scan_exhausted() {
            job.complete().map_err(|error| SerialPortPumpError::Adapter(
                crate::serial_host_adapter::SerialHostAdapterError::Client(
                    crate::serial_client_sessions::SerialClientStationError::Discovery(error)
                )
            ))?;
            report.completed = true;
        }
        Ok(report)
    }

    /// Open or replace the physical handle for a new Station generation or
    /// serial configuration revision. The Host supplies the platform opener.
    pub fn activate<E>(
        &mut self,
        generation: u64,
        config_revision: u64,
        open: impl FnOnce() -> Result<P, E>,
    ) -> Result<(), SerialPortLifecycleError<E>> {
        self.adapter = None;
        self.phase = SerialPortLifecyclePhase::Stopped;
        self.generation = generation;
        self.config_revision = config_revision;
        self.retry_at_ms = None;
        self.open_attempts = 0;
        self.last_error = None;
        self.try_open(open)
    }

    /// Niagara changed()/reconfigure path for serial network properties.
    ///
    /// A physical-port or line-parameter change invalidates the old handle.
    /// The old adapter is dropped before the Host opener is called, ensuring
    /// that one physical RS-485 port is never held by two protocol sessions.
    /// The caller must pass a new monotonically increasing config revision.
    pub fn reconfigure<E>(
        &mut self,
        generation: u64,
        previous_config_revision: u64,
        next_config_revision: u64,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        open: impl FnOnce() -> Result<P, E>,
    ) -> Result<(), SerialPortLifecycleError<E>> {
        self.check_identity(generation, previous_config_revision)?;
        if next_config_revision <= previous_config_revision {
            return Err(SerialPortLifecycleError::StaleConfigRevision {
                expected: previous_config_revision.saturating_add(1),
                actual: next_config_revision,
            });
        }

        // Release the old OS handle before acquiring the new serial settings.
        self.adapter = None;
        self.config_revision = next_config_revision;
        self.retry_at_ms = None;
        self.phase = SerialPortLifecyclePhase::Stopped;
        match self.try_open(open) {
            Ok(()) => Ok(()),
            Err(error) => {
                let delay = Self::backoff_delay(
                    self.open_attempts,
                    base_delay_ms,
                    maximum_delay_ms,
                );
                self.retry_at_ms = Some(now_ms.saturating_add(delay));
                self.phase = SerialPortLifecyclePhase::Backoff;
                self.last_error = Some("serial reconfiguration open failed".to_owned());
                Err(error)
            }
        }
    }

    /// Retry only after the scheduled backoff and only for the active
    /// Station generation/configuration. Stale workers cannot reopen a port.
    pub fn retry<E>(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        open: impl FnOnce() -> Result<P, E>,
    ) -> Result<(), SerialPortLifecycleError<E>> {
        self.check_identity(generation, config_revision)?;
        if self.phase != SerialPortLifecyclePhase::Backoff {
            return Err(SerialPortLifecycleError::NotRunning);
        }
        let retry_at_ms = self.retry_at_ms.unwrap_or(u64::MAX);
        if now_ms < retry_at_ms {
            return Err(SerialPortLifecycleError::RetryNotDue { retry_at_ms });
        }
        match self.try_open(open) {
            Ok(()) => Ok(()),
            Err(error) => {
                let delay = Self::backoff_delay(self.open_attempts, base_delay_ms, maximum_delay_ms);
                self.retry_at_ms = Some(now_ms.saturating_add(delay));
                self.phase = SerialPortLifecyclePhase::Backoff;
                self.last_error = Some("serial port reopen failed".to_owned());
                Err(error)
            }
        }
    }

    /// Drop the OS handle immediately after a read/write failure and schedule
    /// a bounded exponential retry. Caller passes the original I/O error text.
    pub fn record_io_failure(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        error: impl Into<String>,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
    ) -> Result<u64, SerialPortLifecycleError<std::convert::Infallible>> {
        self.check_identity(generation, config_revision)?;
        self.adapter = None;
        self.open_attempts = self.open_attempts.saturating_add(1);
        self.last_error = Some(error.into());
        let delay = Self::backoff_delay(
            self.open_attempts,
            base_delay_ms,
            maximum_delay_ms,
        );
        let retry_at_ms = now_ms.saturating_add(delay);
        self.retry_at_ms = Some(retry_at_ms);
        self.phase = SerialPortLifecyclePhase::Backoff;
        Ok(retry_at_ms)
    }

    pub fn stop(&mut self, generation: u64) -> Result<(), SerialPortLifecycleError<std::convert::Infallible>> {
        if generation != self.generation {
            return Err(SerialPortLifecycleError::StaleGeneration {
                expected: self.generation,
                actual: generation,
            });
        }
        self.adapter = None;
        self.phase = SerialPortLifecyclePhase::Stopped;
        self.retry_at_ms = None;
        self.last_error = None;
        Ok(())
    }

    fn try_open<E>(
        &mut self,
        open: impl FnOnce() -> Result<P, E>,
    ) -> Result<(), SerialPortLifecycleError<E>> {
        match open() {
            Ok(port) => {
                self.adapter = Some(SerialHostAdapter::new(port));
                self.phase = SerialPortLifecyclePhase::Open;
                self.open_attempts = 0;
                self.retry_at_ms = None;
                self.last_error = None;
                Ok(())
            }
            Err(error) => {
                self.adapter = None;
                self.phase = SerialPortLifecyclePhase::Faulted;
                self.open_attempts = self.open_attempts.saturating_add(1);
                Err(SerialPortLifecycleError::Open(error))
            }
        }
    }

    fn check_identity<E>(
        &self,
        generation: u64,
        config_revision: u64,
    ) -> Result<(), SerialPortLifecycleError<E>> {
        if generation != self.generation {
            return Err(SerialPortLifecycleError::StaleGeneration {
                expected: self.generation,
                actual: generation,
            });
        }
        if config_revision != self.config_revision {
            return Err(SerialPortLifecycleError::StaleConfigRevision {
                expected: self.config_revision,
                actual: config_revision,
            });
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
    use std::io::{self, Cursor, Read, Write};

    #[derive(Debug, Default)]
    struct FakePort(Cursor<Vec<u8>>);
    impl Read for FakePort {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.0.read(bytes)
        }
    }
    impl Write for FakePort {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }

    #[derive(Debug, Default)]
    struct LoopbackPort { rx: std::collections::VecDeque<u8>, tx: Vec<u8> }
    impl Read for LoopbackPort {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.rx.is_empty() { return Err(io::ErrorKind::WouldBlock.into()); }
            let count = out.len().min(self.rx.len());
            for slot in out.iter_mut().take(count) { *slot = self.rx.pop_front().unwrap(); }
            Ok(count)
        }
    }
    impl Write for LoopbackPort {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.tx.extend_from_slice(bytes);
            if self.tx.len() >= 8 && self.rx.is_empty() {
                let unit = self.tx[0];
                let function = self.tx[1];
                let mut response = vec![unit, function, 2, 0x56, 0x78];
                let mut crc = 0xffffu16;
                for byte in &response {
                    crc ^= u16::from(*byte);
                    for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 }; }
                }
                response.push(crc as u8);
                response.push((crc >> 8) as u8);
                self.rx.extend(response);
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }

    #[derive(Debug, Default)]
    struct SilentPort;
    impl Read for SilentPort {
        fn read(&mut self, _out: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
    impl Write for SilentPort {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> { Ok(bytes.len()) }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }

    #[test]
    fn host_service_discovery_retires_serial_silence_and_finishes_scan() {
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut station = crate::serial_client_sessions::AsyncSerialClientStationRuntime::new(
            crate::profiles::AsyncSerialNetworkConfig::default(), 0x3a, 92, 3, bridge,
        );
        station.start();
        let mut host = SerialPortLifecycle::default();
        host.activate(92, 5, || Ok::<_, &'static str>(SilentPort)).unwrap();
        let mut job = crate::discovery::DiscoveryJob::new(crate::discovery::DiscoveryRequest {
            first_unit_id: 8, last_unit_id: 8, page_size: 1,
        }).unwrap();
        let strategy = crate::discovery::DiscoveryProbeStrategy {
            probe_id: "host-rtu-fc03-register-zero".into(),
            function_code: 3, start_address: 0, quantity: 1,
        };
        let queued = host.service_discovery(
            92, 5, &mut station, &mut job, &strategy, 1000, 100, 100, 1000,
        ).unwrap();
        assert!(queued.queued_probe);
        assert!(!queued.completed);
        let timed_out = host.service_discovery(
            92, 5, &mut station, &mut job, &strategy, 1101, 100, 100, 1000,
        ).unwrap();
        assert!(timed_out.completed);
        assert_eq!(timed_out.applied_probes, 1);
        assert_eq!(job.phase(), crate::discovery::DiscoveryPhase::Completed);
        assert_eq!(job.attempted_count(), 1);
        assert_eq!(job.discovered_count(), 0);
        assert_eq!(job.in_flight_unit_id(), None);
        host.stop(92).unwrap();
        station.stop();
    }

    #[test]
    fn host_service_discovery_drives_serial_learn_to_completion() {
        let bridge = crate::station_bridge::StationModbusBridge::new(&[]).unwrap();
        let mut station = crate::serial_client_sessions::AsyncSerialClientStationRuntime::new(
            crate::profiles::AsyncSerialNetworkConfig::default(), 0x3a, 91, 3, bridge,
        );
        station.start();
        let mut host = SerialPortLifecycle::default();
        host.activate(91, 4, || Ok::<_, &'static str>(LoopbackPort::default())).unwrap();
        let mut job = crate::discovery::DiscoveryJob::new(crate::discovery::DiscoveryRequest {
            first_unit_id: 7, last_unit_id: 7, page_size: 1,
        }).unwrap();
        let strategy = crate::discovery::DiscoveryProbeStrategy {
            probe_id: "host-rtu-fc04-register-four".into(),
            function_code: 4, start_address: 4, quantity: 1,
        };
        let queued = host.service_discovery(
            91, 4, &mut station, &mut job, &strategy, 1000, 1000, 100, 1000,
        ).unwrap();
        assert!(queued.queued_probe);
        assert!(!queued.completed);
        let completed = host.service_discovery(
            91, 4, &mut station, &mut job, &strategy, 1010, 1000, 100, 1000,
        ).unwrap();
        assert!(completed.completed);
        assert_eq!(completed.applied_probes, 1);
        assert_eq!(job.phase(), crate::discovery::DiscoveryPhase::Completed);
        assert_eq!(job.discovered_count(), 1);
        assert_eq!(job.attempted_count(), 1);
        host.stop(91).unwrap();
        station.stop();
    }

    #[test]
    fn activate_owns_one_adapter_for_the_active_generation() {
        let mut lifecycle = SerialPortLifecycle::default();
        lifecycle.activate(7, 3, || Ok::<_, &'static str>(FakePort::default())).unwrap();
        assert_eq!(lifecycle.phase(), SerialPortLifecyclePhase::Open);
        assert_eq!(lifecycle.generation(), 7);
        assert_eq!(lifecycle.config_revision(), 3);
        assert!(lifecycle.adapter().is_some());
    }

    #[test]
    fn io_failure_drops_handle_and_retry_is_generation_fenced() {
        let mut lifecycle = SerialPortLifecycle::default();
        lifecycle.activate(11, 4, || Ok::<_, &'static str>(FakePort::default())).unwrap();
        let retry_at = lifecycle.record_io_failure(11, 4, 100, "device removed", 25, 200).unwrap();
        assert_eq!(retry_at, 125);
        assert!(lifecycle.adapter().is_none());
        assert_eq!(lifecycle.phase(), SerialPortLifecyclePhase::Backoff);

        assert_eq!(
            lifecycle.retry(10, 4, 125, 25, 200, || Ok::<_, &'static str>(FakePort::default())),
            Err(SerialPortLifecycleError::StaleGeneration { expected: 11, actual: 10 })
        );
        assert_eq!(
            lifecycle.retry(11, 4, 124, 25, 200, || Ok::<_, &'static str>(FakePort::default())),
            Err(SerialPortLifecycleError::RetryNotDue { retry_at_ms: 125 })
        );
        lifecycle.retry(11, 4, 125, 25, 200, || Ok::<_, &'static str>(FakePort::default())).unwrap();
        assert_eq!(lifecycle.phase(), SerialPortLifecyclePhase::Open);
        assert_eq!(lifecycle.open_attempts(), 0);
    }

    #[test]
    fn reconfigure_releases_old_port_and_fences_previous_revision() {
        let mut lifecycle = SerialPortLifecycle::default();
        lifecycle.activate(4, 2, || Ok::<_, &'static str>(FakePort::default())).unwrap();
        lifecycle.reconfigure(4, 2, 3, 50, 10, 100, || {
            Ok::<_, &'static str>(FakePort::default())
        }).unwrap();
        assert_eq!(lifecycle.config_revision(), 3);
        assert_eq!(lifecycle.phase(), SerialPortLifecyclePhase::Open);
        assert!(matches!(
            lifecycle.reconfigure(4, 2, 4, 60, 10, 100, || Ok::<_, &'static str>(FakePort::default())),
            Err(SerialPortLifecycleError::StaleConfigRevision { expected: 3, actual: 2 })
        ));
    }

    #[test]
    fn failed_serial_reconfigure_schedules_retry_for_new_revision() {
        let mut lifecycle = SerialPortLifecycle::default();
        lifecycle.activate(4, 2, || Ok::<_, &'static str>(FakePort::default())).unwrap();
        assert_eq!(
            lifecycle.reconfigure(4, 2, 3, 50, 10, 100, || Err::<FakePort, _>("port busy")),
            Err(SerialPortLifecycleError::Open("port busy"))
        );
        assert_eq!(lifecycle.config_revision(), 3);
        assert_eq!(lifecycle.phase(), SerialPortLifecyclePhase::Backoff);
        assert_eq!(lifecycle.retry_at_ms(), Some(60));
        assert!(lifecycle.adapter().is_none());
    }

    #[test]
    fn backoff_saturates_and_stop_prevents_reopen() {
        assert_eq!(SerialPortLifecycle::<FakePort>::backoff_delay(1, 100, 500), 100);
        assert_eq!(SerialPortLifecycle::<FakePort>::backoff_delay(3, 100, 500), 400);
        assert_eq!(SerialPortLifecycle::<FakePort>::backoff_delay(4, 100, 500), 500);

        let mut lifecycle = SerialPortLifecycle::default();
        lifecycle.activate(2, 1, || Ok::<_, &'static str>(FakePort::default())).unwrap();
        lifecycle.stop(2).unwrap();
        assert_eq!(lifecycle.phase(), SerialPortLifecyclePhase::Stopped);
        assert!(lifecycle.adapter().is_none());
    }

    #[test]
    fn failed_reopen_schedules_the_next_bounded_retry_and_checks_config_revision() {
        let mut lifecycle = SerialPortLifecycle::default();
        lifecycle.activate(5, 9, || Ok::<_, &'static str>(FakePort::default())).unwrap();
        lifecycle.record_io_failure(5, 9, 10, "removed", 20, 100).unwrap();

        assert_eq!(
            lifecycle.retry(5, 8, 30, 20, 100, || Ok::<_, &'static str>(FakePort::default())),
            Err(SerialPortLifecycleError::StaleConfigRevision { expected: 9, actual: 8 })
        );
        assert_eq!(
            lifecycle.retry(5, 9, 30, 20, 100, || Err::<FakePort, _>("busy")),
            Err(SerialPortLifecycleError::Open("busy"))
        );
        assert_eq!(lifecycle.phase(), SerialPortLifecyclePhase::Backoff);
        assert_eq!(lifecycle.retry_at_ms(), Some(70));
        assert_eq!(lifecycle.open_attempts(), 2);
    }

}

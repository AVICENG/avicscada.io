//! Generation-fenced lifecycle for a Host-opened Modbus TCP client socket.
//!
//! The Host performs DNS/connect and returns only an already-connected stream.
//! This supervisor owns the adapter lifetime and retry schedule, preventing an
//! obsolete Station generation or endpoint revision from reopening a socket.
use std::io::{Read, Write};

use crate::tcp_client_host_adapter::TcpClientHostAdapter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpClientLifecyclePhase { Stopped, Connected, Backoff, Faulted }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcpClientLifecycleError<E> {
    NotRunning,
    RetryNotDue { retry_at_ms: u64 },
    StaleGeneration { expected: u64, actual: u64 },
    StaleConfigRevision { expected: u64, actual: u64 },
    Open(E),
}

#[derive(Debug)]
pub struct TcpClientHostLifecycle<S> {
    adapter: Option<TcpClientHostAdapter<S>>,
    phase: TcpClientLifecyclePhase,
    generation: u64,
    config_revision: u64,
    open_attempts: u32,
    retry_at_ms: Option<u64>,
    last_error: Option<String>,
}

impl<S: Read + Write> Default for TcpClientHostLifecycle<S> {
    fn default() -> Self {
        Self {
            adapter: None,
            phase: TcpClientLifecyclePhase::Stopped,
            generation: 0,
            config_revision: 0,
            open_attempts: 0,
            retry_at_ms: None,
            last_error: None,
        }
    }
}

impl<S: Read + Write> TcpClientHostLifecycle<S> {
    pub fn phase(&self) -> TcpClientLifecyclePhase { self.phase }
    pub fn generation(&self) -> u64 { self.generation }
    pub fn config_revision(&self) -> u64 { self.config_revision }
    pub fn open_attempts(&self) -> u32 { self.open_attempts }
    pub fn retry_at_ms(&self) -> Option<u64> { self.retry_at_ms }
    pub fn last_error(&self) -> Option<&str> { self.last_error.as_deref() }
    pub fn adapter(&self) -> Option<&TcpClientHostAdapter<S>> { self.adapter.as_ref() }
    pub fn adapter_mut(&mut self) -> Option<&mut TcpClientHostAdapter<S>> { self.adapter.as_mut() }

    /// Host opener must finish DNS/connect and return a live stream before
    /// this method marks the Station transport Connected.
    pub fn activate<E>(
        &mut self,
        generation: u64,
        config_revision: u64,
        open_connected: impl FnOnce() -> Result<S, E>,
    ) -> Result<(), TcpClientLifecycleError<E>> {
        self.adapter = None;
        self.phase = TcpClientLifecyclePhase::Stopped;
        self.generation = generation;
        self.config_revision = config_revision;
        self.retry_at_ms = None;
        self.open_attempts = 0;
        self.last_error = None;
        self.try_open(open_connected)
    }

    pub fn retry<E>(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
        open_connected: impl FnOnce() -> Result<S, E>,
    ) -> Result<(), TcpClientLifecycleError<E>> {
        self.check_identity(generation, config_revision)?;
        if self.phase != TcpClientLifecyclePhase::Backoff {
            return Err(TcpClientLifecycleError::NotRunning);
        }
        let retry_at_ms = self.retry_at_ms.unwrap_or(u64::MAX);
        if now_ms < retry_at_ms {
            return Err(TcpClientLifecycleError::RetryNotDue { retry_at_ms });
        }
        match self.try_open(open_connected) {
            Ok(()) => Ok(()),
            Err(error) => {
                let delay = Self::backoff_delay(self.open_attempts, base_delay_ms, maximum_delay_ms);
                self.retry_at_ms = Some(now_ms.saturating_add(delay));
                self.phase = TcpClientLifecyclePhase::Backoff;
                self.last_error = Some("TCP client reconnect failed".to_owned());
                Err(error)
            }
        }
    }

    pub fn record_io_failure(
        &mut self,
        generation: u64,
        config_revision: u64,
        now_ms: u64,
        error: impl Into<String>,
        base_delay_ms: u64,
        maximum_delay_ms: u64,
    ) -> Result<u64, TcpClientLifecycleError<std::convert::Infallible>> {
        self.check_identity(generation, config_revision)?;
        self.adapter = None;
        self.open_attempts = self.open_attempts.saturating_add(1);
        self.last_error = Some(error.into());
        let delay = Self::backoff_delay(self.open_attempts, base_delay_ms, maximum_delay_ms);
        let retry_at_ms = now_ms.saturating_add(delay);
        self.retry_at_ms = Some(retry_at_ms);
        self.phase = TcpClientLifecyclePhase::Backoff;
        Ok(retry_at_ms)
    }

    pub fn stop(
        &mut self,
        generation: u64,
    ) -> Result<(), TcpClientLifecycleError<std::convert::Infallible>> {
        if generation != self.generation {
            return Err(TcpClientLifecycleError::StaleGeneration {
                expected: self.generation, actual: generation,
            });
        }
        self.adapter = None;
        self.phase = TcpClientLifecyclePhase::Stopped;
        self.retry_at_ms = None;
        self.last_error = None;
        Ok(())
    }

    fn try_open<E>(
        &mut self,
        open_connected: impl FnOnce() -> Result<S, E>,
    ) -> Result<(), TcpClientLifecycleError<E>> {
        match open_connected() {
            Ok(stream) => {
                self.adapter = Some(TcpClientHostAdapter::new(stream));
                self.phase = TcpClientLifecyclePhase::Connected;
                self.open_attempts = 0;
                self.retry_at_ms = None;
                self.last_error = None;
                Ok(())
            }
            Err(error) => {
                self.adapter = None;
                self.phase = TcpClientLifecyclePhase::Faulted;
                self.open_attempts = self.open_attempts.saturating_add(1);
                Err(TcpClientLifecycleError::Open(error))
            }
        }
    }

    fn check_identity<E>(
        &self, generation: u64, config_revision: u64,
    ) -> Result<(), TcpClientLifecycleError<E>> {
        if generation != self.generation {
            return Err(TcpClientLifecycleError::StaleGeneration {
                expected: self.generation, actual: generation,
            });
        }
        if config_revision != self.config_revision {
            return Err(TcpClientLifecycleError::StaleConfigRevision {
                expected: self.config_revision, actual: config_revision,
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
    use std::io::{self, Cursor};

    #[derive(Debug, Default)]
    struct FakeStream(Cursor<Vec<u8>>);
    impl Read for FakeStream {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> { self.0.read(bytes) }
    }
    impl Write for FakeStream {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> { self.0.write(bytes) }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }

    #[test]
    fn activate_requires_host_connected_stream_and_owns_adapter() {
        let mut lifecycle = TcpClientHostLifecycle::default();
        lifecycle.activate(4, 8, || Ok::<_, &'static str>(FakeStream::default())).unwrap();
        assert_eq!(lifecycle.phase(), TcpClientLifecyclePhase::Connected);
        assert_eq!(lifecycle.generation(), 4);
        assert_eq!(lifecycle.config_revision(), 8);
        assert!(lifecycle.adapter().is_some());
    }

    #[test]
    fn reconnect_is_generation_and_endpoint_revision_fenced() {
        let mut lifecycle = TcpClientHostLifecycle::default();
        lifecycle.activate(9, 2, || Ok::<_, &'static str>(FakeStream::default())).unwrap();
        assert_eq!(lifecycle.record_io_failure(9, 2, 100, "peer reset", 50, 500).unwrap(), 150);
        assert!(lifecycle.adapter().is_none());
        assert_eq!(
            lifecycle.retry(8, 2, 150, 50, 500, || Ok::<_, &'static str>(FakeStream::default())),
            Err(TcpClientLifecycleError::StaleGeneration { expected: 9, actual: 8 })
        );
        assert_eq!(
            lifecycle.retry(9, 1, 150, 50, 500, || Ok::<_, &'static str>(FakeStream::default())),
            Err(TcpClientLifecycleError::StaleConfigRevision { expected: 2, actual: 1 })
        );
        lifecycle.retry(9, 2, 150, 50, 500, || Ok::<_, &'static str>(FakeStream::default())).unwrap();
        assert_eq!(lifecycle.phase(), TcpClientLifecyclePhase::Connected);
    }

    #[test]
    fn failed_reconnect_uses_bounded_backoff_and_stop_cancels_retry() {
        let mut lifecycle = TcpClientHostLifecycle::default();
        lifecycle.activate(3, 1, || Ok::<_, &'static str>(FakeStream::default())).unwrap();
        lifecycle.record_io_failure(3, 1, 10, "closed", 20, 60).unwrap();
        assert_eq!(
            lifecycle.retry(3, 1, 30, 20, 60, || Err::<FakeStream, _>("refused")),
            Err(TcpClientLifecycleError::Open("refused"))
        );
        assert_eq!(lifecycle.retry_at_ms(), Some(70));
        assert_eq!(TcpClientHostLifecycle::<FakeStream>::backoff_delay(5, 20, 60), 60);
        lifecycle.stop(3).unwrap();
        assert_eq!(lifecycle.phase(), TcpClientLifecyclePhase::Stopped);
        assert!(lifecycle.adapter().is_none());
    }
}

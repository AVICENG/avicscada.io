//! Fail-closed per-request epoch RPC for a separate Station Runtime process.
//!
//! The connector must establish a local OS-authenticated channel (Linux
//! SO_PEERCRED or Windows Named Pipe server-token SID) before returning a
//! stream, and the returned stream must enforce the supplied absolute deadline.
//! This module never caches the epoch and never accepts the caller's epoch.

use crate::host_control::{HOST_CONTROL_CONTRACT, HOST_CONTROL_VERSION};
use crate::host_control_transport::{read_host_control_frame, write_host_control_frame};
use crate::station_control_handshake::SupervisorEpochSource;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub trait EpochRpcStream: Read + Write + Send {}
impl<T: Read + Write + Send> EpochRpcStream for T {}

/// OS connector contract for a one-shot Supervisor epoch query.
/// Implementations must authenticate the Supervisor peer before returning.
pub trait SupervisorEpochRpcConnector: Send + Sync {
    fn connect_authenticated(\n        &self,\n        deadline: Instant,\n        request_id: &str,\n    ) -> io::Result<Box<dyn EpochRpcStream>>;
}

/// A live remote epoch source. A fresh authenticated connection and owner
/// query are performed on every call; any timeout, malformed response,
/// correlation mismatch, unavailable Supervisor, or zero epoch fails closed.
pub struct SupervisorEpochRpcSource<C> {
    connector: C,
    timeout: Duration,
}

impl<C: SupervisorEpochRpcConnector> SupervisorEpochRpcSource<C> {
    pub fn new(connector: C, timeout: Duration) -> io::Result<Self> {
        if timeout.is_zero() || timeout > Duration::from_secs(30) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Supervisor epoch RPC timeout must be in 1ms..=30s",
            ));
        }
        Ok(Self { connector, timeout })
    }

    fn query(&self) -> io::Result<u64> {
        static REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(1);
        let sequence = REQUEST_SEQUENCE.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |current| current.checked_add(1),
        ).map_err(|_| io::Error::other("Supervisor epoch RPC sequence exhausted"))?;
        let request_id = format!("epoch-rpc-{sequence}");
        let deadline = Instant::now() + self.timeout;
        let mut stream = self.connector.connect_authenticated(deadline, &request_id)?;
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Supervisor epoch RPC deadline exceeded during peer admission",
            ));
        }

        let request = serde_json::to_vec(&json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_VERSION,
            "request_id": request_id,
            "operation": "supervisor_epoch",
            "payload": {}
        })).map_err(io::Error::other)?;
        write_host_control_frame(&mut stream, &request)?;
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Supervisor epoch RPC deadline exceeded while sending request",
            ));
        }
        let response = read_host_control_frame(&mut stream)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "Supervisor closed epoch RPC")
        })?;
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Supervisor epoch RPC deadline exceeded while reading response",
            ));
        }
        let value: Value = serde_json::from_slice(&response).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "Supervisor epoch RPC returned invalid JSON")
        })?;
        if value.get("contract").and_then(Value::as_str) != Some(HOST_CONTROL_CONTRACT)
            || value.get("version").and_then(Value::as_u64) != Some(HOST_CONTROL_VERSION)
            || value.get("request_id").and_then(Value::as_str) != Some(request_id.as_str())
            || value.get("ok").and_then(Value::as_bool) != Some(true)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Supervisor epoch RPC response authentication/correlation failed",
            ));
        }
        value.pointer("/result/epoch")
            .and_then(Value::as_u64)
            .filter(|epoch| *epoch != 0)
            .ok_or_else(|| io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Supervisor returned no live durable epoch",
            ))
    }
}

impl<C: SupervisorEpochRpcConnector> SupervisorEpochSource for SupervisorEpochRpcSource<C> {
    fn current_epoch(&self) -> io::Result<u64> {
        self.query()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ResponseStream(Cursor<Vec<u8>>);

    impl Read for ResponseStream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.read(buffer)
        }
    }

    impl Write for ResponseStream {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            Ok(buffer.len())
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }

    struct TestConnector {
        epoch: u64,
        calls: AtomicUsize,
    }

    impl SupervisorEpochRpcConnector for TestConnector {
        fn connect_authenticated(\n            &self,\n            _deadline: Instant,\n            request_id: &str,\n        ) -> io::Result<Box<dyn EpochRpcStream>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let response = serde_json::to_vec(&json!({
                "contract": HOST_CONTROL_CONTRACT,
                "version": HOST_CONTROL_VERSION,
                "request_id": request_id,
                "ok": true,
                "result": {"epoch": self.epoch}
            })).unwrap();
            let mut framed = Vec::new();
            write_host_control_frame(&mut framed, &response).unwrap();
            Ok(Box::new(ResponseStream(Cursor::new(framed))))
        }
    }

    #[test]
    fn epoch_source_queries_on_every_resolve_and_rejects_zero() {
        let connector = TestConnector { epoch: 17, calls: AtomicUsize::new(0) };
        let source = SupervisorEpochRpcSource::new(connector, Duration::from_secs(1)).unwrap();
        assert_eq!(source.current_epoch().unwrap(), 17);
        assert_eq!(source.current_epoch().unwrap(), 17);
        assert_eq!(source.connector.calls.load(Ordering::Relaxed), 2);

        let zero = TestConnector { epoch: 0, calls: AtomicUsize::new(0) };
        let source = SupervisorEpochRpcSource::new(zero, Duration::from_secs(1)).unwrap();
        assert_eq!(source.current_epoch().unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn rejects_invalid_timeout() {
        assert!(SupervisorEpochRpcSource::new(
            TestConnector { epoch: 1, calls: AtomicUsize::new(0) },
            Duration::ZERO,
        ).is_err());
        assert!(SupervisorEpochRpcSource::new(
            TestConnector { epoch: 1, calls: AtomicUsize::new(0) },
            Duration::from_secs(31),
        ).is_err());
    }
}

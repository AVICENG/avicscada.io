//! Read-only remote client for the Runtime Host local control socket.
//!
//! The operating system authenticates this process at the Runtime Host UDS
//! boundary through SO_PEERCRED and the configured UID/GID allowlist. This
//! client does not carry credentials in the request and exposes no mutations.

#![cfg(target_os = "linux")]

use crate::host_resource_inventory::HostResourceInventory;
use serde_json::Value;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const MAX_FRAME_BYTES: usize = 64 * 1024;
static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
pub struct RemoteHostControlConfig {
    pub socket_path: PathBuf,
    pub request_timeout: Duration,
}

impl RemoteHostControlConfig {
    pub fn new(socket_path: impl Into<PathBuf>, request_timeout: Duration) -> io::Result<Self> {
        let config = Self {
            socket_path: socket_path.into(),
            request_timeout,
        };
        if !config.socket_path.is_absolute()
            || config.request_timeout.is_zero()
            || config.request_timeout > Duration::from_secs(30)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Runtime Host socket path must be absolute and timeout must be 1ms..=30s",
            ));
        }
        Ok(config)
    }
}

/// A bounded, read-only client. Each call opens one connection so a stale or
/// replaced socket cannot leave a long-lived transport silently attached.
#[derive(Clone, Debug)]
pub struct RemoteHostControlClient {
    config: RemoteHostControlConfig,
}

impl RemoteHostControlClient {
    pub fn new(config: RemoteHostControlConfig) -> Self {
        Self { config }
    }

    pub fn list_host_resources(&self) -> io::Result<HostResourceInventory> {
        self.request("list_host_resources", Value::Object(Default::default()))
            .and_then(|value| {
                serde_json::from_value(value).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Runtime Host returned an invalid resource inventory",
                    )
                })
            })
    }

    fn request(&self, operation: &str, payload: Value) -> io::Result<Value> {
        let request_id = format!(
            "engineering-host-{}-{}",
            std::process::id(),
            NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed)
        );
        let body = serde_json::to_vec(&serde_json::json!({
            "contract": crate::host_control::HOST_CONTROL_CONTRACT,
            "version": crate::host_control::HOST_CONTROL_VERSION,
            "request_id": request_id,
            "operation": operation,
            "payload": payload
        }))
        .map_err(|_| io::Error::other("Host Control request serialization failed"))?;
        if body.is_empty() || body.len() > MAX_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Host Control request exceeds frame bounds",
            ));
        }

        let mut stream = UnixStream::connect(&self.config.socket_path)?;
        stream.set_read_timeout(Some(self.config.request_timeout))?;
        stream.set_write_timeout(Some(self.config.request_timeout))?;
        write_frame(&mut stream, &body)?;
        let response = read_frame(&mut stream)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Runtime Host closed without a response",
            )
        })?;
        let response: Value = serde_json::from_slice(&response).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Runtime Host response is not JSON",
            )
        })?;
        let object = response.as_object().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Runtime Host response is not an object",
            )
        })?;
        if object.get("contract").and_then(Value::as_str)
            != Some(crate::host_control::HOST_CONTROL_CONTRACT)
            || object.get("version").and_then(Value::as_u64)
                != Some(crate::host_control::HOST_CONTROL_VERSION)
            || object.get("request_id").and_then(Value::as_str) != Some(request_id.as_str())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Runtime Host response envelope does not match the request",
            ));
        }
        if object.get("ok").and_then(Value::as_bool) != Some(true) {
            let code = object
                .get("error")
                .and_then(Value::as_object)
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("host_control_request_failed");
            return Err(io::Error::other(format!(
                "Runtime Host rejected request: {code}"
            )));
        }
        object.get("result").cloned().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "Runtime Host result is missing")
        })
    }
}

fn write_frame(stream: &mut UnixStream, body: &[u8]) -> io::Result<()> {
    let length = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Host Control frame too large"))?;
    stream.write_all(&length.to_be_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn read_frame(stream: &mut UnixStream) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    let mut received = 0;
    while received < header.len() {
        match stream.read(&mut header[received..])? {
            0 if received == 0 => return Ok(None),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Runtime Host response header is truncated",
                ))
            }
            count => received += count,
        }
    }
    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Runtime Host response frame length is outside bounds",
        ));
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    std::str::from_utf8(&body).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Runtime Host response is not UTF-8",
        )
    })?;
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_control_runtime::HostControlRuntime;
    use crate::host_control_uds::{UdsHostControlConfig, UdsHostControlServer, UdsPeerCredentials};
    use crate::worker_registry::WorkerRegistry;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn remote_client_reads_inventory_through_authenticated_runtime_host_uds() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!(
            "avic-host-inventory-e2e-{}-{}",
            std::process::id(),
            NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).expect("create isolated test root");
        let state_dir = root.join("state");
        let runtime_dir = root.join("runtime");
        std::fs::create_dir(&state_dir).expect("create Supervisor state directory");
        std::fs::create_dir(&runtime_dir).expect("create Runtime Host endpoint directory");
        std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700))
            .expect("protect Supervisor state directory");
        std::fs::set_permissions(&runtime_dir, std::fs::Permissions::from_mode(0o700))
            .expect("protect Runtime Host endpoint directory");

        let shutdown = Arc::new(AtomicBool::new(false));
        let host = HostControlRuntime::start_production(
            &state_dir,
            WorkerRegistry::empty(),
            Arc::clone(&shutdown),
        )
        .expect("start production Host Control owner");
        let client = host.client();
        let host_uid = unsafe { libc::geteuid() };
        let core_uid = unsafe { libc::geteuid() };
        let core_gid = unsafe { libc::getegid() };
        let socket_path = runtime_dir.join("runtime-host.sock");
        let server = UdsHostControlServer::bind(UdsHostControlConfig {
            socket_path: socket_path.clone(),
            host_uid,
            allowed_peers: vec![UdsPeerCredentials {
                uid: core_uid,
                gid: core_gid,
            }],
            connection_workers: 2,
            request_timeout: Duration::from_secs(5),
        })
        .expect("bind production UDS transport");
        let server_shutdown = Arc::clone(&shutdown);
        let server_thread = std::thread::spawn(move || {
            server.run(client, server_shutdown)
        });

        let config = RemoteHostControlConfig::new(&socket_path, Duration::from_secs(5))
            .expect("configure remote Runtime Host client");
        let inventory = RemoteHostControlClient::new(config)
            .list_host_resources()
            .expect("read inventory through authenticated UDS transport");
        assert_eq!(inventory.schema_version, 1);

        shutdown.store(true, Ordering::Release);
        server_thread
            .join()
            .expect("join Runtime Host UDS listener")
            .expect("stop Runtime Host UDS listener cleanly");
        host.shutdown().expect("stop Runtime Host owner thread");
        std::fs::remove_dir_all(&root).expect("remove isolated test directories");
    }

    #[test]
    fn config_rejects_relative_paths_and_unbounded_timeouts() {
        assert!(RemoteHostControlConfig::new("runtime.sock", Duration::from_secs(1)).is_err());
        assert!(RemoteHostControlConfig::new("/run/avic/runtime.sock", Duration::ZERO).is_err());
        assert!(
            RemoteHostControlConfig::new("/run/avic/runtime.sock", Duration::from_secs(31))
                .is_err()
        );
    }

    #[test]
    fn config_accepts_absolute_socket_and_bounded_timeout() {
        let config = RemoteHostControlConfig::new("/run/avic/runtime.sock", Duration::from_secs(5))
            .expect("valid remote Host Control configuration");
        assert_eq!(config.socket_path, PathBuf::from("/run/avic/runtime.sock"));
        assert_eq!(config.request_timeout, Duration::from_secs(5));
    }

    #[test]
    fn framed_request_round_trips_over_local_socket() {
        let (mut writer, mut reader) = UnixStream::pair().expect("socket pair");
        let body = br#"{"operation":"list_host_resources"}"#;
        write_frame(&mut writer, body).expect("write bounded frame");
        assert_eq!(
            read_frame(&mut reader).expect("read bounded frame"),
            Some(body.to_vec())
        );
    }

    #[test]
    fn frame_reader_rejects_oversized_response_before_allocation() {
        let (mut writer, mut reader) = UnixStream::pair().expect("socket pair");
        writer
            .write_all(&((MAX_FRAME_BYTES as u32) + 1).to_be_bytes())
            .expect("write oversized length");
        let error = read_frame(&mut reader).expect_err("oversized frame must fail");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn frame_reader_rejects_truncated_header() {
        let (mut writer, mut reader) = UnixStream::pair().expect("socket pair");
        writer.write_all(&[0, 0]).expect("write partial header");
        drop(writer);
        let error = read_frame(&mut reader).expect_err("truncated header must fail");
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}

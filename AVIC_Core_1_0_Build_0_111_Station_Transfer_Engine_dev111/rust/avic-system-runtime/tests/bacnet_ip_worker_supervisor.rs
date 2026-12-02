//! Exact-process integration: the BACnet/IP C Worker must be launchable,
//! READY-validated and STOP-v1 reaped by the Rust WorkerSupervisor.
//!
//! CI supplies AVIC_BACNET_C_WORKER_PATH after the native CMake build.

use avic_system_runtime::ipc::WorkerScope;
use avic_system_runtime::lifecycle::WorkerIdentity;
use avic_system_runtime::{RestartPolicy, WorkerSpec, WorkerState, WorkerSupervisor};
use sha2::{Digest, Sha256};
use std::net::UdpSocket;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn rust_supervisor_owns_bacnet_ip_worker_ready_and_stop_lifecycle() {
    let Some(executable) = std::env::var_os("AVIC_BACNET_C_WORKER_PATH") else {
        eprintln!("skipped: AVIC_BACNET_C_WORKER_PATH is not set (BACnet CI sets it)");
        return;
    };
    let executable = PathBuf::from(executable);
    assert!(executable.is_absolute(), "BACnet Worker path must be absolute");
    assert!(executable.is_file(), "BACnet Worker executable is missing");

    // Reserve an ephemeral UDP port, then release it before the Worker binds.
    let local_port = UdpSocket::bind(("127.0.0.1", 0))
        .expect("loopback UDP is required for BACnet/IP")
        .local_addr()
        .expect("read ephemeral UDP port")
        .port();

    let worker_id = "a1111111-b222-4333-8444-555555555555".to_owned();
    let executable_sha256 =
        format!("{:x}", Sha256::digest(std::fs::read(&executable).expect("read Worker binary")));
    let spec = WorkerSpec {
        id: worker_id.clone(),
        executable,
        expected_executable_sha256: executable_sha256.clone(),
        expected_scope: WorkerScope {
            installation_id: "install-bacnet-rust-it".into(),
            project_id: "project-bacnet-rust-it".into(),
            station_id: "station-bacnet-rust-it".into(),
            driver_instance_id: "driver-bacnet-rust-it".into(),
            worker_id: worker_id.clone(),
        },
        expected_identity: WorkerIdentity {
            worker_id: worker_id.clone(),
            driver_id: "bacnet-ip".into(),
            package_version: "0.1.0".into(),
            package_sha256: "a".repeat(64),
            executable_sha256,
            ipc_contract_version: "1.0".into(),
            capabilities: ["point.read".to_owned(), "diagnostics.read".to_owned()]
                .into_iter()
                .collect(),
        },
        args: Vec::new(),
        initial_config: Some(serde_json::json!({
            "protocol": "bacnet-ip",
            "host": "127.0.0.1",
            "port": 47808,
            "local_port": local_port,
            "device_instance": 1234,
            "timeout_ms": 1000
        })),
        restart: RestartPolicy {
            max_restarts: 0,
            initial_backoff: Duration::from_millis(100),
            maximum_backoff: Duration::from_millis(500),
        },
    };

    let mut supervisor = WorkerSupervisor::new();
    supervisor.start(spec).expect("Rust Supervisor must spawn BACnet C Worker");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        supervisor.watchdog_tick();
        let status = supervisor.status(&worker_id).expect("Worker status");
        if status.state == WorkerState::Running {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "BACnet C Worker did not complete Rust-owned READY/configure/start; state={:?}",
            status.state
        );
        thread::sleep(Duration::from_millis(10));
    }

    // WorkerSpec.initial_config selects the strict STOP v1 path. Rust must
    // validate the exact ACK, close stdin, drain EOF and reap the OS process.
    let stopped = supervisor
        .stop(&worker_id)
        .expect("BACnet C Worker must complete STOP v1 and bounded reap");
    assert_eq!(stopped.state, WorkerState::Stopped);
    assert_eq!(
        supervisor.status(&worker_id).expect("stopped Worker status").state,
        WorkerState::Stopped
    );
}

//! BACnet/IP must run through the production Rust Host Control path.
//! The test creates a protected, digest-pinned native Worker registry and
//! drives Register -> Start(READY) -> Stop(STOP v1 + EOF + OS reap).
//! No Python process, adapter or protocol runtime participates.

use avic_system_runtime::host_control::{
    HostControlRequest, HOST_CONTROL_CONTRACT, HOST_CONTROL_MUTATION_VERSION,
};
use avic_system_runtime::host_generation_ledger::HostGenerationLedger;
use avic_system_runtime::host_instance_table::{HostInstanceState, HostInstanceTable};
use avic_system_runtime::ipc::WorkerScope;
use avic_system_runtime::lifecycle::WorkerIdentity;
use avic_system_runtime::worker_registry::WorkerRegistry;
use avic_system_runtime::{
    RestartPolicy, WatchdogAction, WorkerSpec, WorkerState, WorkerSupervisor,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn host_request(operation: &str, payload: Value, request_id: &str) -> HostControlRequest {
    let bytes = serde_json::to_vec(&json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": HOST_CONTROL_MUTATION_VERSION,
        "request_id": request_id,
        "operation": operation,
        "payload": payload
    }))
    .unwrap();
    HostControlRequest::parse(&bytes).expect("strict Host Control request")
}

fn permissions(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

#[test]
fn bacnet_ip_register_rejects_direct_start_without_staged_provisioning() {
    let Some(executable) = std::env::var_os("AVIC_BACNET_C_WORKER_PATH") else {
        eprintln!("skipped: AVIC_BACNET_C_WORKER_PATH is not set (BACnet CI sets it)");
        return;
    };
    let executable = PathBuf::from(executable);
    assert!(
        executable.is_absolute(),
        "BACnet Worker path must be absolute"
    );
    assert!(executable.is_file(), "BACnet Worker executable is missing");

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let state_dir = std::env::temp_dir().join(format!("avic-bacnet-rust-host-{nonce}"));
    let worker_root = state_dir.join("workers");
    fs::create_dir_all(&worker_root).expect("create protected test directory");
    permissions(&state_dir, 0o700);

    let worker_name = if cfg!(windows) {
        "avic-bacnet-c-worker.exe"
    } else {
        "avic-bacnet-c-worker"
    };
    let trusted_executable = worker_root.join(worker_name);
    fs::copy(&executable, &trusted_executable).expect("copy BACnet C Worker into registry root");
    permissions(&trusted_executable, 0o500);
    permissions(&worker_root, 0o500);
    let executable_sha256 = format!(
        "{:x}",
        Sha256::digest(fs::read(&trusted_executable).expect("read trusted Worker"))
    );

    let worker_id = "a1111111-b222-4333-8444-555555555555";
    let template_id = "bacnet-ip-template";
    let local_port = UdpSocket::bind(("127.0.0.1", 0))
        .expect("loopback UDP required")
        .local_addr()
        .expect("read ephemeral UDP port")
        .port();

    let registry_document = json!({
        "contract": "avic.runtime.worker-registry",
        "version": 2,
        "worker_root": "workers",
        "workers": [{
            "id": template_id,
            "runtime_profile": "native_c",
            "executable": worker_name,
            "executable_sha256": executable_sha256,
            "args": [],
            "autostart": false,
            "critical": false,
            "worker_config": {
                "protocol": "bacnet-ip",
                "host": "127.0.0.1",
                "port": 47808,
                "local_port": local_port,
                "device_instance": 1234,
                "timeout_ms": 1000
            },
            "scope": {
                "installation_id": "template-install",
                "project_id": "template-project",
                "station_id": "template-station",
                "driver_instance_id": "template-driver",
                "worker_id": worker_id
            },
            "identity": {
                "driver_id": "bacnet-ip",
                "package_version": "0.1.0",
                "package_sha256": "a".repeat(64),
                "ipc_contract_version": "1.0",
                "capabilities": ["point.read", "diagnostics.read"]
            },
            "restart": {
                "max_restarts": 0,
                "initial_backoff_ms": 100,
                "maximum_backoff_ms": 500
            }
        }],
        "profiles": [{
            "profile_id": "bacnet-ip-v1",
            "template_worker_id": template_id,
            "driver_id": "bacnet-ip",
            "config_schema_version": 1,
            "config_schema": {
                "protocol": "string",
                "host": "string",
                "port": "unsigned_integer",
                "local_port": "unsigned_integer",
                "device_instance": "unsigned_integer",
                "timeout_ms": "unsigned_integer"
            }
        }]
    });
    let registry_bytes = serde_json::to_vec(&registry_document).unwrap();
    let registry_path = state_dir.join("worker-registry.json");
    fs::write(&registry_path, &registry_bytes).expect("write pinned registry");
    permissions(&registry_path, 0o600);
    let registry_sha256 = format!("{:x}", Sha256::digest(&registry_bytes));
    let registry = WorkerRegistry::load(&registry_path, &registry_sha256)
        .expect("load digest-pinned trusted BACnet profile");

    let descriptor = json!({
        "profile_id": "bacnet-ip-v1",
        "installation_id": "install-bacnet-rust-it",
        "project_id": "project-bacnet-rust-it",
        "station_id": "station-bacnet-rust-it",
        "driver_instance_id": "driver-bacnet-rust-it",
        "generation": 1,
        "config_schema_version": 1,
        "config": {
            "protocol": "bacnet-ip",
            "host": "127.0.0.1",
            "port": 47808,
            "local_port": local_port,
            "device_instance": 1234,
            "timeout_ms": 1000
        }
    });

    let ledger_path = state_dir.join("driver-generations.jsonl");
    let mut ledger =
        HostGenerationLedger::open(&ledger_path).expect("open durable generation ledger");
    let mut table = HostInstanceTable::new();
    let mut supervisor = WorkerSupervisor::new();

    let registered: Value = serde_json::from_slice(
        &host_request(
            "register_driver_instance",
            json!({"descriptor": descriptor}),
            "bacnet-register-001",
        )
        .dispatch_with_instance_state(
            &mut supervisor,
            &registry,
            &mut table,
            Some(&mut ledger),
        ),
    )
    .unwrap();
    assert_eq!(registered["ok"], true, "register response: {registered}");
    assert_eq!(registered["result"]["disposition"], "registered");
    assert_eq!(
        table
            .get(
                "install-bacnet-rust-it",
                "project-bacnet-rust-it",
                "station-bacnet-rust-it",
                "driver-bacnet-rust-it"
            )
            .unwrap()
            .state,
        HostInstanceState::Prepared
    );
    // Direct Start is deliberately rejected: production activation must pass
    // through trusted manifest provisioning and the staged Runtime handshake.
    let started: Value = serde_json::from_slice(
        &host_request(
            "start_driver_instance",
            json!({
                "installation_id": "install-bacnet-rust-it",
                "project_id": "project-bacnet-rust-it",
                "station_id": "station-bacnet-rust-it",
                "driver_instance_id": "driver-bacnet-rust-it"
            }),
            "bacnet-start-001",
        )
        .dispatch_with_instance_state(
            &mut supervisor,
            &registry,
            &mut table,
            Some(&mut ledger),
        ),
    )
    .unwrap();
    assert_eq!(
        started["ok"], false,
        "unprovisioned direct start must fail: {started}"
    );
    assert_eq!(started["error"]["code"], "staged_start_dispatch_required");
    assert_eq!(
        supervisor.worker_count(),
        0,
        "direct Start must not spawn a Worker"
    );
    assert_eq!(
        table
            .get(
                "install-bacnet-rust-it",
                "project-bacnet-rust-it",
                "station-bacnet-rust-it",
                "driver-bacnet-rust-it"
            )
            .unwrap()
            .state,
        HostInstanceState::Prepared
    );
    drop(supervisor);
    drop(ledger);
    permissions(&trusted_executable, 0o700);
    permissions(&worker_root, 0o700);
    permissions(&state_dir, 0o700);
    fs::remove_dir_all(&state_dir).expect("remove test fixture");
}

fn kill_worker_process(pid: u32) {
    #[cfg(unix)]
    let status = Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .expect("invoke kill for BACnet Worker fault injection");
    #[cfg(windows)]
    let status = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .status()
        .expect("invoke taskkill for BACnet Worker fault injection");
    assert!(
        status.success(),
        "failed to terminate BACnet Worker PID {pid}"
    );
}

#[test]
fn bacnet_c_worker_process_crash_restarts_with_new_generation() {
    let Some(executable) = std::env::var_os("AVIC_BACNET_C_WORKER_PATH") else {
        eprintln!("skipped: AVIC_BACNET_C_WORKER_PATH is not set (BACnet CI sets it)");
        return;
    };
    let executable = PathBuf::from(executable);
    assert!(
        executable.is_absolute(),
        "BACnet Worker path must be absolute"
    );
    assert!(executable.is_file(), "BACnet Worker executable is missing");

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let state_dir = std::env::temp_dir().join(format!("avic-bacnet-crash-restart-{nonce}"));
    let worker_root = state_dir.join("workers");
    fs::create_dir_all(&worker_root).expect("create protected Worker directory");
    permissions(&state_dir, 0o700);

    let worker_name = if cfg!(windows) {
        "avic-bacnet-c-worker.exe"
    } else {
        "avic-bacnet-c-worker"
    };
    let trusted_executable = worker_root.join(worker_name);
    fs::copy(&executable, &trusted_executable).expect("copy pinned BACnet Worker");
    permissions(&trusted_executable, 0o500);
    permissions(&worker_root, 0o500);
    let executable_sha256 = format!(
        "{:x}",
        Sha256::digest(fs::read(&trusted_executable).expect("read pinned Worker"))
    );

    let worker_id = "a1111111-b222-4333-8444-555555555555";
    let spec = WorkerSpec {
        id: worker_id.to_owned(),
        executable: trusted_executable,
        expected_executable_sha256: executable_sha256.clone(),
        expected_scope: WorkerScope {
            installation_id: "install-bacnet-crash-it".into(),
            project_id: "project-bacnet-crash-it".into(),
            station_id: "station-bacnet-crash-it".into(),
            driver_instance_id: "driver-bacnet-crash-it".into(),
            worker_id: worker_id.into(),
        },
        expected_identity: WorkerIdentity {
            worker_id: worker_id.into(),
            driver_id: "bacnet-ip".into(),
            package_version: "0.1.0".into(),
            package_sha256: "a".repeat(64),
            executable_sha256,
            ipc_contract_version: "1.0".into(),
            capabilities: [
                "point.read",
                "point.poll_batch",
                "history.read",
                "schedule.discover",
                "schedule.details.read",
                "schedule.calendar.read",
                "diagnostics.read",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        },
        args: Vec::new(),
        // Deferred start sends INITIALIZE and waits at authenticated READY.
        // CONFIGURE is intentionally not released in this process-lifecycle test.
        initial_config: Some(json!({})),
        restart: RestartPolicy {
            max_restarts: 1,
            initial_backoff: Duration::from_millis(20),
            maximum_backoff: Duration::from_millis(40),
        },
    };

    let mut supervisor = WorkerSupervisor::new();
    let initial = supervisor
        .start_deferred(spec)
        .expect("spawn BACnet C Worker behind READY barrier");
    assert_eq!(initial.restart_count, 0);

    let ready_deadline = Instant::now() + Duration::from_secs(8);
    let first = loop {
        supervisor.watchdog_tick();
        let status = supervisor
            .status(worker_id)
            .expect("read first Worker status");
        if status.state == WorkerState::Ready {
            break status;
        }
        assert!(
            Instant::now() < ready_deadline,
            "BACnet Worker did not reach authenticated READY: {status:?}"
        );
        thread::sleep(Duration::from_millis(5));
    };
    let first_pid = first.pid.expect("READY Worker must have an OS PID");
    let first_generation = supervisor
        .generation(worker_id)
        .expect("read first Worker generation");

    // Simulate an ungraceful process crash, not a graceful STOP request.
    kill_worker_process(first_pid);

    let restart_deadline = Instant::now() + Duration::from_secs(10);
    let mut process_spawned = false;
    let mut second = None;
    while Instant::now() < restart_deadline {
        let events = supervisor.watchdog_tick();
        process_spawned |= events.iter().any(|event| {
            event.worker_id == worker_id && event.action == WatchdogAction::ProcessSpawned
        });
        let status = supervisor
            .status(worker_id)
            .expect("read restarted Worker status");
        if process_spawned
            && status.state == WorkerState::Ready
            && status.pid != Some(first_pid)
        {
            second = Some(status);
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }

    let second = second.expect("watchdog must restart BACnet Worker and authenticate READY");
    assert_eq!(second.restart_count, 1);
    assert_ne!(second.pid, Some(first_pid));
    assert!(
        supervisor.generation(worker_id).unwrap() > first_generation,
        "restarted BACnet Worker must receive a strictly newer generation"
    );

    supervisor
        .stop(worker_id)
        .expect("STOP/reap restarted BACnet Worker");
    permissions(&worker_root, 0o700);
    permissions(&state_dir, 0o700);
    fs::remove_dir_all(&state_dir).expect("remove crash/restart fixture");
}

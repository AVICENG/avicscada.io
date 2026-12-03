//! Modbus TCP must run through the production Rust Host Control path.
//! The test creates a protected, digest-pinned native Worker registry and
//! drives Register -> Start(READY) -> Stop(STOP v1 + EOF + OS reap).
//! No Python process, adapter or protocol runtime participates.

use avic_system_runtime::host_control::{
    HostControlRequest, HOST_CONTROL_CONTRACT, HOST_CONTROL_MUTATION_VERSION,
};
use avic_system_runtime::host_generation_ledger::HostGenerationLedger;
use avic_system_runtime::host_instance_table::{HostInstanceState, HostInstanceTable};
use avic_system_runtime::worker_registry::WorkerRegistry;
use avic_system_runtime::WorkerSupervisor;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
fn modbus_tcp_register_start_stop_is_owned_by_rust_host_control() {
    let Some(executable) = std::env::var_os("AVIC_MODBUS_TCP_C_WORKER_PATH") else {
        eprintln!("skipped: AVIC_MODBUS_TCP_C_WORKER_PATH is not set (Modbus CI sets it)");
        return;
    };
    let executable = PathBuf::from(executable);
    assert!(
        executable.is_absolute(),
        "Modbus Worker path must be absolute"
    );
    assert!(executable.is_file(), "Modbus Worker executable is missing");

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let state_dir = std::env::temp_dir().join(format!("avic-modbus-tcp-rust-host-{nonce}"));
    let worker_root = state_dir.join("workers");
    fs::create_dir_all(&worker_root).expect("create protected test directory");
    permissions(&state_dir, 0o700);

    let worker_name = if cfg!(windows) {
        "avic-modbus-tcp-c-worker.exe"
    } else {
        "avic-modbus-tcp-c-worker"
    };
    let trusted_executable = worker_root.join(worker_name);
    fs::copy(&executable, &trusted_executable).expect("copy Modbus C Worker into registry root");
    permissions(&trusted_executable, 0o500);
    permissions(&worker_root, 0o500);
    let executable_sha256 = format!(
        "{:x}",
        Sha256::digest(fs::read(&trusted_executable).expect("read trusted Worker"))
    );

    let worker_id = "a1111111-b222-4333-8444-555555555555";
    let template_id = "modbus-tcp-template";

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
                "protocol": "modbus-tcp",
                "host": "127.0.0.1",
                "port": 502,
                "unit_id": 7,
                "timeout": 2.0
            },
            "scope": {
                "installation_id": "template-install",
                "project_id": "template-project",
                "station_id": "template-station",
                "driver_instance_id": "template-driver",
                "worker_id": worker_id
            },
            "identity": {
                "driver_id": "modbus-tcp",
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
            "profile_id": "modbus-tcp-v1",
            "template_worker_id": template_id,
            "driver_id": "modbus-tcp",
            "config_schema_version": 1,
            "config_schema": {
                "protocol": "string",
                "host": "string",
                "port": "unsigned_integer",
                "unit_id": "unsigned_integer",
                "timeout": "number"
            }
        }]
    });
    let registry_bytes = serde_json::to_vec(&registry_document).unwrap();
    let registry_path = state_dir.join("worker-registry.json");
    fs::write(&registry_path, &registry_bytes).expect("write pinned registry");
    permissions(&registry_path, 0o600);
    let registry_sha256 = format!("{:x}", Sha256::digest(&registry_bytes));
    let registry = WorkerRegistry::load(&registry_path, &registry_sha256)
        .expect("load digest-pinned trusted Modbus profile");

    let descriptor = json!({
        "profile_id": "modbus-tcp-v1",
        "installation_id": "install-modbus-tcp-rust-it",
        "project_id": "project-modbus-tcp-rust-it",
        "station_id": "station-modbus-tcp-rust-it",
        "driver_instance_id": "driver-modbus-tcp-rust-it",
        "generation": 1,
        "config_schema_version": 1,
        "config": {
            "protocol": "modbus-tcp",
            "host": "127.0.0.1",
            "port": 502,
                "unit_id": 7,
                "timeout": 2.0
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
            "modbus-tcp-register-001",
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
                "install-modbus-rust-it",
                "project-modbus-rust-it",
                "station-modbus-rust-it",
                "driver-modbus-rust-it"
            )
            .unwrap()
            .state,
        HostInstanceState::Prepared
    );

    let started: Value = serde_json::from_slice(
        &host_request(
            "start_driver_instance",
            json!({
                "installation_id": "install-modbus-rust-it",
                "project_id": "project-modbus-rust-it",
                "station_id": "station-modbus-rust-it",
                "driver_instance_id": "driver-modbus-rust-it"
            }),
            "modbus-tcp-start-001",
        )
        .dispatch_with_instance_state(
            &mut supervisor,
            &registry,
            &mut table,
            Some(&mut ledger),
        ),
    )
    .unwrap();
    assert_eq!(started["ok"], true, "start response: {started}");
    assert_eq!(started["result"]["state"], "running");
    assert_eq!(
        table
            .get(
                "install-modbus-rust-it",
                "project-modbus-rust-it",
                "station-modbus-rust-it",
                "driver-modbus-rust-it"
            )
            .unwrap()
            .state,
        HostInstanceState::Active
    );

    let stopped: Value = serde_json::from_slice(
        &host_request(
            "stop_driver_instance",
            json!({
                "installation_id": "install-modbus-rust-it",
                "project_id": "project-modbus-rust-it",
                "station_id": "station-modbus-rust-it",
                "driver_instance_id": "driver-modbus-rust-it"
            }),
            "modbus-tcp-stop-001",
        )
        .dispatch_with_instance_state(
            &mut supervisor,
            &registry,
            &mut table,
            Some(&mut ledger),
        ),
    )
    .unwrap();
    assert_eq!(stopped["ok"], true, "stop response: {stopped}");
    assert_eq!(stopped["result"]["state"], "stopped");
    assert_eq!(
        table
            .get(
                "install-modbus-rust-it",
                "project-modbus-rust-it",
                "station-modbus-rust-it",
                "driver-modbus-rust-it"
            )
            .unwrap()
            .state,
        HostInstanceState::Stopped
    );

    drop(supervisor);
    drop(ledger);
    permissions(&trusted_executable, 0o700);
    permissions(&worker_root, 0o700);
    permissions(&state_dir, 0o700);
    fs::remove_dir_all(&state_dir).expect("remove test fixture");
}

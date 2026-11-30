use avic_system_runtime::{
    RestartPolicy, WorkerIdentity, WorkerScope, WorkerSpec, WorkerState, WorkerSupervisor,
};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn standalone_supervisor_starts_real_child_through_initialize_configure_start() {
    let executable = PathBuf::from(env!("CARGO_BIN_EXE_avic-host-test-worker"));
    let executable_sha256 = format!("{:x}", Sha256::digest(std::fs::read(&executable).unwrap()));
    let scope = WorkerScope {
        installation_id: "test-installation".into(),
        project_id: "test-project".into(),
        station_id: "test-station".into(),
        driver_instance_id: "test-driver-instance".into(),
        worker_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5".into(),
    };
    let identity = WorkerIdentity {
        worker_id: scope.worker_id.clone(),
        driver_id: "test-native-worker".into(),
        package_version: "test-fixture-1.0".into(),
        package_sha256: "a".repeat(64),
        executable_sha256: executable_sha256.clone(),
        ipc_contract_version: "1.0".into(),
        capabilities: ["test.lifecycle".to_owned()].into_iter().collect(),
    };
    let spec = WorkerSpec {
        id: "test-driver-instance".into(),
        executable,
        expected_executable_sha256: executable_sha256,
        expected_scope: scope,
        expected_identity: identity,
        args: Vec::<OsString>::new(),
        initial_config: Some(serde_json::json!({
            "protocol":"test",
            "sample_rate_ms":100
        })),
        restart: RestartPolicy {
            max_restarts: 1,
            initial_backoff: Duration::from_millis(25),
            maximum_backoff: Duration::from_millis(100),
        },
    };

    let mut supervisor = WorkerSupervisor::new();
    let started = supervisor
        .start(spec)
        .expect("trusted test worker must spawn");
    assert_eq!(started.state, WorkerState::Starting);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        supervisor.watchdog_tick();
        let status = supervisor.status("test-driver-instance").unwrap();
        if status.state == WorkerState::Running {
            break;
        }
        assert!(
            !matches!(
                status.state,
                WorkerState::Quarantined | WorkerState::RestartLimitReached | WorkerState::Exited
            ),
            "test Worker failed startup: {status:?}"
        );
        assert!(
            Instant::now() < deadline,
            "Worker did not complete startup handshake"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        supervisor.status("test-driver-instance").unwrap().state,
        WorkerState::Running
    );
    let stopped = supervisor.stop("test-driver-instance").unwrap();
    assert_eq!(stopped.state, WorkerState::Stopped);
}

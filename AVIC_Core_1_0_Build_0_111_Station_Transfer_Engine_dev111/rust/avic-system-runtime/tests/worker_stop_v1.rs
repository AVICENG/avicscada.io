use avic_system_runtime::ipc::WorkerScope;
use avic_system_runtime::lifecycle::WorkerIdentity;
use avic_system_runtime::{RestartPolicy, WorkerSpec, WorkerState, WorkerSupervisor};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn production_worker_stop_v1_ack_is_correlated_identity_bound_and_reaped() {
    let executable = PathBuf::from(env!("CARGO_BIN_EXE_avic-host-test-worker"));
    let executable_sha256 = format!("{:x}", Sha256::digest(std::fs::read(&executable).unwrap()));
    let worker_id = "11111111-2222-4333-8444-555555555555".to_owned();
    let driver_id = "test-stop-v1".to_owned();
    let spec = WorkerSpec {
        id: worker_id.clone(),
        executable,
        expected_executable_sha256: executable_sha256.clone(),
        expected_scope: WorkerScope {
            installation_id: "install-stop-test".into(),
            project_id: "project-stop-test".into(),
            station_id: "station-stop-test".into(),
            driver_instance_id: "driver-stop-test".into(),
            worker_id: worker_id.clone(),
        },
        expected_identity: WorkerIdentity {
            worker_id,
            driver_id,
            package_version: "test-fixture-1.0".into(),
            package_sha256: "a".repeat(64),
            executable_sha256,
            ipc_contract_version: "1.0".into(),
            capabilities: ["test.lifecycle".to_owned()].into_iter().collect(),
        },
        args: Vec::new(),
        initial_config: Some(serde_json::json!({"test_mode":true})),
        restart: RestartPolicy {
            max_restarts: 0,
            initial_backoff: Duration::from_millis(10),
            maximum_backoff: Duration::from_millis(20),
        },
    };

    let mut supervisor = WorkerSupervisor::new();
    supervisor.start(spec).unwrap();

    let startup_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        supervisor.watchdog_tick();
        if supervisor.status("11111111-2222-4333-8444-555555555555").unwrap().state
            == WorkerState::Running
        {
            break;
        }
        assert!(
            Instant::now() < startup_deadline,
            "test Worker did not complete initialize/configure/start"
        );
        thread::sleep(Duration::from_millis(10));
    }

    let stopped = supervisor
        .stop("11111111-2222-4333-8444-555555555555")
        .unwrap();
    assert_eq!(stopped.state, WorkerState::Stopped);
    assert_eq!(
        supervisor
            .status("11111111-2222-4333-8444-555555555555")
            .unwrap()
            .state,
        WorkerState::Stopped
    );
}

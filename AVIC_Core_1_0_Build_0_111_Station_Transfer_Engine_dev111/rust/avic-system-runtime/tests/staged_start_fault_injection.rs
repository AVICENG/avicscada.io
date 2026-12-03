use avic_system_runtime::{
    ipc::WorkerScope, lifecycle::WorkerIdentity, RestartPolicy, WorkerSpec, WorkerState,
    WorkerSupervisor,
};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn dev571_1_real_silent_worker_completes_stop_v1_and_os_reap() {
    // This exercises the real child process and the production Supervisor
    // lifecycle. The test-only argument is required because Supervisor
    // deliberately strips arbitrary inherited environment variables.
    let executable = PathBuf::from(env!("CARGO_BIN_EXE_avic-host-test-worker"));
    let executable_sha256 = format!("{:x}", Sha256::digest(std::fs::read(&executable).unwrap()));
    let worker_id = "a1111111-b222-4333-8444-555555555555";
    let scope = WorkerScope {
        installation_id: "test-installation".into(),
        project_id: "test-project".into(),
        station_id: "test-station".into(),
        driver_instance_id: worker_id.into(),
        worker_id: worker_id.into(),
    };
    let identity = WorkerIdentity {
        worker_id: worker_id.into(),
        driver_id: "test-native-worker".into(),
        package_version: "test-fixture-1.0".into(),
        package_sha256: "a".repeat(64),
        executable_sha256: executable_sha256.clone(),
        ipc_contract_version: "1.0".into(),
        capabilities: ["test.lifecycle".to_owned()].into_iter().collect(),
    };
    let spec = WorkerSpec {
        id: worker_id.into(),
        executable,
        expected_executable_sha256: executable_sha256,
        expected_scope: scope,
        expected_identity: identity,
        args: vec!["--silent-before-ready".into()],
        initial_config: Some(serde_json::json!({"protocol":"test"})),
        restart: RestartPolicy {
            max_restarts: 0,
            initial_backoff: Duration::from_millis(10),
            maximum_backoff: Duration::from_millis(20),
        },
    };

    let mut supervisor = WorkerSupervisor::new();
    let started = supervisor.start_deferred(spec).expect("deferred spawn");
    assert_eq!(started.state, WorkerState::Starting);
    let observation_deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < observation_deadline {
        supervisor.watchdog_tick();
        assert_eq!(
            supervisor.lifecycle_state(worker_id).unwrap(),
            avic_system_runtime::lifecycle::WorkerLifecycleState::Starting,
            "silent Worker must not publish authenticated READY"
        );
        assert!(
            supervisor.ready_process_identity(worker_id).is_err(),
            "READY process identity must not be available before READY"
        );
        thread::sleep(Duration::from_millis(10));
    }

    let stopped = supervisor.stop(worker_id).expect("STOP v1 and OS reap");
    assert_eq!(stopped.state, WorkerState::Stopped);
    assert_eq!(
        supervisor.lifecycle_state(worker_id).unwrap(),
        avic_system_runtime::lifecycle::WorkerLifecycleState::Stopped
    );
    assert!(
        supervisor.ready_process_identity(worker_id).is_err(),
        "READY identity must never be published"
    );
}

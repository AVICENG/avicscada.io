use avic_system_runtime::ipc::WorkerScope;
use avic_system_runtime::lifecycle::WorkerIdentity;
use avic_system_runtime::{RestartPolicy, WorkerSpec, WorkerState, WorkerSupervisor};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

fn worker_spec() -> WorkerSpec {
    let executable = PathBuf::from(env!("CARGO_BIN_EXE_avic-host-test-worker"));
    let executable_sha256 = format!("{:x}", Sha256::digest(std::fs::read(&executable).unwrap()));
    let worker_id = "11111111-2222-4333-8444-555555555555".to_owned();
    WorkerSpec {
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
            driver_id: "test-stop-v1".into(),
            package_version: "test-fixture-1.0".into(),
            package_sha256: "a".repeat(64),
            executable_sha256,
            ipc_contract_version: "1.0".into(),
            capabilities: ["test.lifecycle".to_owned()].into_iter().collect(),
        },
        args: vec!["--delay-exit-75ms".into()],
        initial_config: Some(serde_json::json!({"test_mode":true})),
        restart: RestartPolicy {
            max_restarts: 0,
            initial_backoff: Duration::from_millis(10),
            maximum_backoff: Duration::from_millis(20),
        },
    }
}

fn wait_until_running(supervisor: &mut WorkerSupervisor) {
    let startup_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        supervisor.watchdog_tick();
        if supervisor
            .status("11111111-2222-4333-8444-555555555555")
            .unwrap()
            .state
            == WorkerState::Running
        {
            return;
        }
        assert!(
            Instant::now() < startup_deadline,
            "test Worker did not complete initialize/configure/start"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn production_worker_stop_v1_ack_is_correlated_identity_bound_and_reaped() {
    let spec = worker_spec();
    let scope = spec.expected_scope.clone();
    let worker_id = spec.id.clone();
    let mut supervisor = WorkerSupervisor::new();
    supervisor.start(spec).unwrap();
    wait_until_running(&mut supervisor);

    // Queue one normal operation immediately before STOP. Its response must
    // be drained by correlation before the STOP ACK, not discarded or mistaken
    // for the STOP acknowledgement.
    let pending_request_id = "66666666-6666-4666-8666-666666666666";
    let pending_request = serde_json::json!({
        "contract":"avic.driver.ipc", "version":1,
        "message_id":pending_request_id, "kind":"read",
        "installation_id":scope.installation_id,
        "project_id":scope.project_id,
        "station_id":scope.station_id,
        "driver_instance_id":scope.driver_instance_id,
        "worker_id":scope.worker_id,
        "generation":1, "sequence":4,
        "sent_at":"2026-12-02T08:00:00.000Z",
        "correlation_id":null, "payload":{}
    });
    supervisor
        .send_frame(&worker_id, &serde_json::to_vec(&pending_request).unwrap())
        .unwrap();

    let stop_started = Instant::now();
    let stopped = supervisor.stop(&worker_id).unwrap();
    assert!(
        stop_started.elapsed() >= Duration::from_millis(50),
        "Supervisor must wait for delayed EOF-triggered process exit"
    );
    assert!(
        stop_started.elapsed() < Duration::from_secs(2),
        "STOP v1 reap must remain bounded"
    );
    assert_eq!(stopped.state, WorkerState::Stopped);
    assert_eq!(
        supervisor.status(&worker_id).unwrap().state,
        WorkerState::Stopped
    );
}

#[test]
fn production_worker_can_be_stopped_while_startup_ack_is_in_flight() {
    let mut supervisor = WorkerSupervisor::new();
    supervisor.start(worker_spec()).unwrap();

    let stopped = supervisor
        .stop("11111111-2222-4333-8444-555555555555")
        .unwrap();
    assert_eq!(stopped.state, WorkerState::Stopped);
}

#[test]
fn production_worker_duplicate_stop_ack_is_quarantined() {
    let mut spec = worker_spec();
    spec.args = vec!["--duplicate-stop-ack".into()];
    let mut supervisor = WorkerSupervisor::new();
    supervisor.start(spec).unwrap();
    wait_until_running(&mut supervisor);

    let result = supervisor.stop("11111111-2222-4333-8444-555555555555");
    assert!(result.is_err(), "duplicate STOP ACK must not be accepted");
    assert_eq!(
        supervisor
            .lifecycle_state("11111111-2222-4333-8444-555555555555")
            .unwrap(),
        avic_system_runtime::lifecycle::WorkerLifecycleState::Quarantined
    );
}

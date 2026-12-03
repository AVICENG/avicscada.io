use avic_system_runtime::{
    host_control_runtime::HostControlRuntime, ipc::WorkerScope, lifecycle::WorkerIdentity,
    worker_registry::WorkerRegistry, RestartPolicy, WorkerSpec, WorkerState, WorkerSupervisor,
};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    let process_identity = supervisor
        .runtime_process_identity("test-driver-instance")
        .expect("Supervisor must capture identity from the live OS process");
    assert!(process_identity.pid > 0);
    assert!(process_identity.start_token > 0);
    assert_eq!(
        process_identity.executable_sha256,
        executable_sha256.to_ascii_lowercase()
    );
    let stopped = supervisor.stop("test-driver-instance").unwrap();
    assert_eq!(stopped.state, WorkerState::Stopped);
}

fn host_control_request(
    version: u64,
    request_id: &str,
    operation: &str,
    payload: serde_json::Value,
) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "contract":"avic.runtime.host",
        "version":version,
        "request_id":request_id,
        "operation":operation,
        "payload":payload
    }))
    .unwrap()
}

#[test]
fn standalone_host_autostarts_registered_worker_and_supports_stop_start_reconciliation() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "avic-runtime-host-integration-{}-{nonce}",
        std::process::id()
    ));
    let config_dir = root.join("config");
    let state_dir = root.join("state");
    let worker_root = config_dir.join("workers");
    std::fs::create_dir_all(&worker_root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).ok();
        std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&worker_root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    let source_worker = PathBuf::from(env!("CARGO_BIN_EXE_avic-host-test-worker"));
    let registered_worker = worker_root.join(if cfg!(windows) {
        "avic-host-test-worker.exe"
    } else {
        "avic-host-test-worker"
    });
    std::fs::copy(&source_worker, &registered_worker).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&registered_worker, std::fs::Permissions::from_mode(0o500))
            .unwrap();
        std::fs::set_permissions(&worker_root, std::fs::Permissions::from_mode(0o500)).unwrap();
    }
    let executable_sha256 = format!(
        "{:x}",
        Sha256::digest(std::fs::read(&registered_worker).unwrap())
    );
    let worker_id = "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d5";
    let document = serde_json::json!({
        "contract":"avic.runtime.worker-registry",
        "version":1,
        "worker_root":"workers",
        "workers":[{
            "id":"fixture-driver-instance",
            "runtime_profile":"native_c",
            "executable":registered_worker
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string(),
            "executable_sha256":executable_sha256,
            "args":[],
            "scope":{
                "installation_id":"test-installation",
                "project_id":"test-project",
                "station_id":"test-station",
                "driver_instance_id":"fixture-driver-instance",
                "worker_id":worker_id
            },
            "identity":{
                "driver_id":"test-native-worker",
                "package_version":"test-fixture-1.0",
                "package_sha256":"a".repeat(64),
                "ipc_contract_version":"1.0",
                "capabilities":["test.lifecycle"]
            },
            "worker_config":{"protocol":"test","sample_rate_ms":100},
            "autostart":true,
            "critical":true,
            "restart":{
                "max_restarts":1,
                "initial_backoff_ms":25,
                "maximum_backoff_ms":100
            }
        }]
    });
    let registry_path = config_dir.join("workers.json");
    let registry_bytes = serde_json::to_vec(&document).unwrap();
    std::fs::write(&registry_path, &registry_bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&registry_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let registry_digest = format!("{:x}", Sha256::digest(&registry_bytes));
    let registry = WorkerRegistry::load(&registry_path, &registry_digest).unwrap();

    let host = HostControlRuntime::start_production(
        &state_dir,
        registry,
        Arc::new(AtomicBool::new(false)),
    )
    .expect("standalone Host must autostart the registered critical Worker");
    let client = host.client();

    let status = client
        .submit(host_control_request(
            1,
            "host-test-status-1",
            "worker_status",
            serde_json::json!({"worker_id":"fixture-driver-instance"}),
        ))
        .unwrap()
        .recv()
        .unwrap()
        .unwrap();
    let status: serde_json::Value = serde_json::from_slice(&status).unwrap();
    assert_eq!(status["ok"], true);
    assert_eq!(status["result"]["state"], "running");

    let stop = client
        .submit(host_control_request(
            2,
            "host-test-stop-1",
            "stop_worker",
            serde_json::json!({"worker_id":"fixture-driver-instance"}),
        ))
        .unwrap()
        .recv()
        .unwrap()
        .unwrap();
    let stop: serde_json::Value = serde_json::from_slice(&stop).unwrap();
    assert_eq!(stop["ok"], true);
    assert_eq!(stop["result"]["state"], "stopped");

    let start = client
        .submit(host_control_request(
            2,
            "host-test-start-2",
            "start_worker",
            serde_json::json!({"worker_id":"fixture-driver-instance"}),
        ))
        .unwrap()
        .recv()
        .unwrap()
        .unwrap();
    let start: serde_json::Value = serde_json::from_slice(&start).unwrap();
    assert_eq!(start["ok"], true);
    assert_eq!(start["result"]["state"], "starting");

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let frame = client
            .submit(host_control_request(
                1,
                "host-test-status-2",
                "worker_status",
                serde_json::json!({"worker_id":"fixture-driver-instance"}),
            ))
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();
        let current: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(current["ok"], true);
        if current["result"]["state"] == "running" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Host did not complete Worker restart handshake"
        );
        thread::sleep(Duration::from_millis(10));
    }

    let stop_again = client
        .submit(host_control_request(
            2,
            "host-test-stop-2",
            "stop_worker",
            serde_json::json!({"worker_id":"fixture-driver-instance"}),
        ))
        .unwrap()
        .recv()
        .unwrap()
        .unwrap();
    let stop_again: serde_json::Value = serde_json::from_slice(&stop_again).unwrap();
    assert_eq!(stop_again["ok"], true);
    assert_eq!(stop_again["result"]["state"], "stopped");

    host.shutdown().unwrap();
    assert!(state_dir.join("supervisor-epoch.log").is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The registry fixture intentionally made both paths non-writable;
        // restore cleanup permissions only after Host has stopped the Worker.
        std::fs::set_permissions(&registered_worker, std::fs::Permissions::from_mode(0o700))
            .unwrap();
        std::fs::set_permissions(&worker_root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}


#[test]
fn deferred_worker_can_withhold_ready_and_still_complete_stop_v1_reap() {
    // This exercises the real child process and the production Supervisor
    // lifecycle. The test-only argument is required because Supervisor
    // deliberately strips arbitrary inherited environment variables.
    let executable = PathBuf::from(env!("CARGO_BIN_EXE_avic-host-test-worker"));
    let executable_sha256 = format!("{:x}", Sha256::digest(std::fs::read(&executable).unwrap()));
    let worker_id = "silent-ready-timeout-worker";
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
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        supervisor.watchdog_tick();
        let status = supervisor.status(worker_id).expect("worker status");
        assert_ne!(status.state, WorkerState::Running, "silent Worker must never reach RUNNING");
        assert_ne!(status.state, WorkerState::Quarantined, "silent Worker must remain alive until STOP");
        assert!(Instant::now() < deadline, "silent Worker exited before STOP");
        if status.state == WorkerState::Starting {
            // Give the child time to consume INITIALIZE and demonstrate that
            // it does not produce READY. Repeated observation is intentional.
            thread::sleep(Duration::from_millis(10));
            if Instant::now() + Duration::from_millis(100) >= deadline {
                break;
            }
        }
        if Instant::now() + Duration::from_millis(100) >= deadline {
            break;
        }
    }

    let stopped = supervisor.stop(worker_id).expect("STOP v1 and OS reap");
    assert_eq!(stopped.state, WorkerState::Stopped);
    assert_eq!(supervisor.lifecycle_state(worker_id).unwrap(), avic_system_runtime::WorkerLifecycleState::Stopped);
    assert!(supervisor.ready_process_identity(worker_id).is_err(), "READY identity must never be published");
}

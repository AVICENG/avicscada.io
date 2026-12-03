//! DEV571-1 staged-start READY-timeout fault-injection test.
//! Nested under host_control::provisioning_fault_injection_tests so the tests
//! can exercise the crate-private transaction without widening production APIs.

use super::*;

#[test]
fn dev571_1_ready_timeout_reaps_real_silent_worker_and_preserves_prepared_memory_state() {
    // Resolve the package binary built by Cargo. The lib unit-test executable
    // lives under target/<profile>/deps; the companion binary is one directory up.
    let current_test = std::env::current_exe().expect("test executable path");
    let debug_dir = current_test
        .parent()
        .and_then(std::path::Path::parent)
        .expect("Cargo target/<profile> directory");
    let default_worker = debug_dir.join(if cfg!(windows) {
        "avic-host-test-worker.exe"
    } else {
        "avic-host-test-worker"
    });
    let worker_path = std::env::var_os("AVIC_HOST_TEST_WORKER_PATH")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
        .unwrap_or(default_worker);
    assert!(
        worker_path.is_file(),
        "cargo test must build avic-host-test-worker: {}",
        worker_path.display()
    );

    let worker_sha256 = format!(
        "{:x}",
        Sha256::digest(std::fs::read(&worker_path).expect("read test Worker"))
    );
    let mut actual_prepared = prepared();
    actual_prepared.spec.executable = worker_path;
    actual_prepared.spec.expected_executable_sha256 = worker_sha256.clone();
    actual_prepared.spec.expected_identity.executable_sha256 = worker_sha256;
    actual_prepared.spec.expected_identity.package_version = "test-fixture-1.0".into();
    actual_prepared.spec.expected_identity.ipc_contract_version = "1.0".into();
    actual_prepared.spec.expected_identity.capabilities =
        ["test.lifecycle".to_owned()].into_iter().collect();
    actual_prepared.spec.args = vec!["--silent-before-ready".into()];

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let ledger_path = std::env::temp_dir().join(format!(
        "avic-staged-ready-timeout-{}-{nonce}.jsonl",
        std::process::id()
    ));
    let descriptor_digest: [u8; 32] = Sha256::digest(b"descriptor-fi").into();
    let mut table = HostInstanceTable::new();
    table
        .insert_prepared_for_test(actual_prepared, descriptor_digest)
        .unwrap();
    let ledger_key = LedgerInstanceKey {
        installation_id: INSTALL.into(),
        project_id: PROJECT.into(),
        station_id: STATION.into(),
        driver_instance_id: INSTANCE.into(),
    };
    let mut ledger = HostGenerationLedger::open(&ledger_path).unwrap();
    ledger
        .register(ledger_key.clone(), 12, descriptor_digest)
        .unwrap();

    let calls = Arc::new(Mutex::new(Calls::default()));
    let dependencies = deps(calls.clone());
    provision(&mut table, &mut ledger, &dependencies).expect("attach manifest provisioning");

    let mut supervisor = crate::WorkerSupervisor::new();
    let mut transaction = StagedStartDriverInstance::begin(
        &mut supervisor,
        &mut table,
        INSTALL.into(),
        PROJECT.into(),
        STATION.into(),
        INSTANCE.into(),
        "dev567-ready-timeout".into(),
        HOST_CONTROL_MUTATION_VERSION,
        &dependencies,
        &mut ledger,
    )
    .expect("spawn silent-before-ready OS child");

    assert_eq!(
        supervisor.lifecycle_state(&worker_id()).unwrap(),
        crate::WorkerLifecycleState::Starting
    );
    let observation_deadline = std::time::Instant::now() + Duration::from_millis(300);
    while std::time::Instant::now() < observation_deadline {
        supervisor.watchdog_tick();
        assert_eq!(
            supervisor.lifecycle_state(&worker_id()).unwrap(),
            crate::WorkerLifecycleState::Starting,
            "silent Worker must not publish READY"
        );
        assert!(
            supervisor.ready_process_identity(&worker_id()).is_err(),
            "READY process identity must remain unavailable"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // Force the actual transaction deadline rather than sleeping ten seconds.
    transaction.ready_deadline = std::time::Instant::now()
        .checked_sub(Duration::from_millis(1))
        .expect("monotonic deadline");

    let response = transaction
        .advance(&mut supervisor, &mut table, &mut ledger, &dependencies)
        .expect("READY timeout must complete rollback");
    let response: Value = serde_json::from_slice(&response).expect("Host Control response");
    assert_eq!(response["ok"], false);
    assert_eq!(response["error"]["code"], "driver_instance_ready_timeout");

    // STOP v1 ACK + Supervisor Stopped is returned only after actual OS reap.
    assert_eq!(
        supervisor.status(&worker_id()).unwrap().state,
        crate::WorkerState::Stopped
    );
    assert_eq!(
        supervisor.lifecycle_state(&worker_id()).unwrap(),
        crate::WorkerLifecycleState::Stopped
    );

    let calls = calls.lock().unwrap();
    assert_eq!(calls.prepare, 0, "Runtime PrepareBinding must not run");
    assert_eq!(calls.prepare, 0, "Runtime PrepareBinding must not be reached");
    assert_eq!(calls.create, 0, "endpoint activation must not be reached");
    assert_eq!(calls.commit, 0, "no endpoint lease may be committed");
    assert_eq!(calls.cleanup, 0, "no endpoint lease may exist");
    assert_eq!(calls.disarm, 0, "no endpoint exists to disarm");
    drop(calls);

    let record = table.get(INSTALL, PROJECT, STATION, INSTANCE).unwrap();
    assert_eq!(record.state, HostInstanceState::Prepared);
    assert!(record.provisioned_manifest.is_some());
    assert!(record.active_session.is_none());
    assert!(!table.endpoint_descriptor_attached(INSTALL, PROJECT, STATION, INSTANCE));
    assert_eq!(ledger.state(&ledger_key), Some(LedgerInstanceState::Prepared));

    // Same live Host can retry from Prepared. A cold Host must fail closed:
    // opening the previous Host epoch's ledger fences Prepared to Quarantined.
    drop(ledger);
    let reopened = HostGenerationLedger::open(&ledger_path).expect("cold reopen ledger");
    assert_eq!(
        reopened.state(&ledger_key),
        Some(LedgerInstanceState::Quarantined)
    );
    drop(reopened);
    let _ = std::fs::remove_file(ledger_path);
}

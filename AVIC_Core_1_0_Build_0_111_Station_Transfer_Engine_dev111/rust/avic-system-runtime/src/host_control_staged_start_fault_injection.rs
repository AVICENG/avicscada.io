//! DEV567–DEV568 staged-start fault-injection tests.
//! These tests are nested under host_control::tests so they can exercise the
//! crate-private transaction without widening the production API.

use super::*;

#[test]
fn dev567_ready_timeout_reaps_real_silent_worker_and_preserves_prepared_memory_state() {
    let Some(worker_path) = std::env::var_os("AVIC_HOST_TEST_WORKER_PATH") else {
        eprintln!("skipped: CI must build avic-host-test-worker and set AVIC_HOST_TEST_WORKER_PATH");
        return;
    };
    let worker_path = PathBuf::from(worker_path);
    assert!(worker_path.is_absolute() && worker_path.is_file());

    let (mut table, mut ledger, ledger_path) = fixture("dev567-ready-timeout");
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

    // STOP v1 ACK + Supervisor's Stopped result is only returned after OS reap.
    assert_eq!(
        supervisor.lifecycle_state(&worker_id()).unwrap(),
        crate::WorkerLifecycleState::Stopped,
        "silent test child must be stopped and reaped"
    );

    let record = table.get(INSTALL, PROJECT, STATION, INSTANCE).unwrap();
    assert_eq!(record.state, HostInstanceState::Prepared);
    assert!(record.provisioned_manifest.is_some());
    assert!(record.active_session.is_none());
    assert!(!table.endpoint_descriptor_attached(INSTALL, PROJECT, STATION, INSTANCE));

    let calls = calls.lock().unwrap();
    assert_eq!(calls.create, 0, "endpoint activation must not be reached");
    assert_eq!(calls.commit, 0, "no endpoint lease may be committed");
    assert_eq!(calls.cleanup, 0, "no endpoint lease may exist");
    assert_eq!(calls.disarm, 0, "endpoint disarm is not needed before activation");
    drop(calls);

    // A live Host may retry from Prepared. A cold Host must fail closed because
    // the durable ledger cannot prove the process-level rollback happened.
    assert_eq!(
        ledger.state(&LedgerInstanceKey {
            installation_id: INSTALL.into(),
            project_id: PROJECT.into(),
            station_id: STATION.into(),
            driver_instance_id: INSTANCE.into(),
        }),
        Some(LedgerInstanceState::Prepared)
    );
    drop(ledger);

    let reopened = HostGenerationLedger::open(&ledger_path).expect("cold reopen ledger");
    assert_eq!(
        reopened.state(&LedgerInstanceKey {
            installation_id: INSTALL.into(),
            project_id: PROJECT.into(),
            station_id: STATION.into(),
            driver_instance_id: INSTANCE.into(),
        }),
        Some(LedgerInstanceState::Quarantined),
        "cold reopen must preserve the fail-closed previous-Host-epoch fence"
    );
    drop(reopened);
    let _ = std::fs::remove_file(ledger_path);
}

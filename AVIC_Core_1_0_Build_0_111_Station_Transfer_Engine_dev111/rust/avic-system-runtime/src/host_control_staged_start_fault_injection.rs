//! DEV567 staged-start READY-timeout fault-injection test.
//! Nested under host_control::provisioning_fault_injection_tests so the tests
//! can exercise the crate-private transaction without widening production APIs.

use crate::control_sync::{BindingDescriptor, ProcessIdentity};
use crate::driver_admission::DriverAdmissionApproval;
use crate::host_control::provisioning_fault_injection_tests::*;
use crate::host_control::*;
use crate::host_generation_ledger::{HostGenerationLedger, LedgerInstanceKey, LedgerInstanceState};
use crate::host_instance_table::{HostInstanceState, HostInstanceTable};
use crate::ipc::WorkerScope;
use crate::session_auth::VerifiedSession;
use crate::worker_ingress::TrustedWorkerIngressBinding;
use crate::worker_registry::PreparedWorkerInstance;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[test]
fn dev567_ready_timeout_reaps_real_silent_worker_and_preserves_prepared_memory_state() {
    let worker_path = crate::host_generation_ledger::test_worker_path();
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

    let ledger_path = crate::host_generation_ledger::test_ledger_path("staged-ready-timeout-fault");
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
    transaction.set_ready_deadline_for_test(
        std::time::Instant::now()
            .checked_sub(Duration::from_millis(1))
            .expect("monotonic deadline"),
    );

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
    assert_eq!(
        calls.prepare, 0,
        "Runtime PrepareBinding must not be reached"
    );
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
    assert_eq!(
        ledger.state(&ledger_key),
        Some(LedgerInstanceState::Prepared)
    );

    // Same live Host can retry from Prepared. A cold Host must fail closed:
    // opening the previous Host epoch's ledger fences Prepared to Quarantined.
    drop(ledger);
    let reopened = HostGenerationLedger::open(&ledger_path).expect("cold reopen ledger");
    assert_eq!(
        reopened.state(&ledger_key),
        Some(LedgerInstanceState::Quarantined)
    );
    drop(reopened);
    crate::host_generation_ledger::remove_test_ledger(&ledger_path);
}

struct Dev568HandshakeAuthority;

impl SessionHandshakeAuthority for Dev568HandshakeAuthority {
    fn attest_ready_session(
        &self,
        scope: &WorkerScope,
        prepared: &PreparedWorkerInstance,
        artifact_id: &str,
        runtime_epoch: u64,
        _process_identity: &ProcessIdentity,
    ) -> Result<RuntimeHandshakeAttestation, &'static str> {
        use crate::session_auth::{create_runtime_proof, verify_runtime_proof, SessionContext};

        let context = SessionContext {
            station_id: scope.station_id.clone(),
            worker_id: scope.worker_id.clone(),
            driver_instance_id: scope.driver_instance_id.clone(),
            artifact_id: artifact_id.to_owned(),
            generation: prepared.artifact_generation,
            epoch: runtime_epoch,
            session_id: format!("session-dev568-{runtime_epoch}"),
            lease_id: format!("lease-dev568-{runtime_epoch}"),
            control_revision: 1,
            protocol_version: 1,
        };
        let descriptor = BindingDescriptor {
            station_id: context.station_id.clone(),
            worker_id: context.worker_id.clone(),
            driver_instance_id: context.driver_instance_id.clone(),
            artifact_id: context.artifact_id.clone(),
            capability_digest: [0x55; 32],
            generation: context.generation,
            epoch: context.epoch,
            session_id: context.session_id.clone(),
            lease_id: context.lease_id.clone(),
            control_revision: context.control_revision,
            protocol_version: context.protocol_version,
            lease_duration_ms: 30_000,
        };
        let proof = create_runtime_proof(
            "dev568-test-key-v1",
            &[0x6a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
        )
        .map_err(|_| "dev568_test_proof_creation_failed")?;
        let verified_session = verify_runtime_proof(
            "dev568-test-key-v1",
            &[0x6a; 32],
            &context,
            &[0x11; 32],
            &[0x22; 32],
            &proof,
        )
        .map_err(|_| "dev568_test_proof_verification_failed")?;
        Ok(RuntimeHandshakeAttestation {
            descriptor,
            verified_session,
        })
    }
}

/// Uses two real Host adapters over the same live owner: PrepareBinding gets
/// a 2 ms reply deadline while rollback commands get 100 ms. The barrier holds
/// the actual owner thread after authenticated READY and before Prepare applies.
struct Dev568OwnerReleaseGuard(Arc<Mutex<Option<std::sync::mpsc::SyncSender<()>>>>);

impl Drop for Dev568OwnerReleaseGuard {
    fn drop(&mut self) {
        if let Some(release) = self.0.lock().unwrap().take() {
            let _ = release.send(());
        }
    }
}

struct Dev568OwnerTimeoutClient {
    normal: crate::station_control_service::HostStationRuntimeControlAdapter,
    short: crate::station_control_service::HostStationRuntimeControlAdapter,
    owner_client: crate::station_control_service::StationRuntimeControlClient,
    release_owner: Arc<Mutex<Option<std::sync::mpsc::SyncSender<()>>>>,
    activate_calls: Arc<std::sync::atomic::AtomicUsize>,
    release_after_prepare_timeout: bool,
}

impl StationRuntimeControlClient for Dev568OwnerTimeoutClient {
    fn register_worker_lane(
        &self,
        approval: DriverAdmissionApproval,
        source_id: &str,
        allowed_point_ids: Vec<String>,
    ) -> Result<(), &'static str> {
        StationRuntimeControlClient::register_worker_lane(
            &self.normal,
            approval,
            source_id,
            allowed_point_ids,
        )
    }

    fn unregister_worker_lane(&self, worker_id: &str) -> Result<(), &'static str> {
        StationRuntimeControlClient::unregister_worker_lane(&self.normal, worker_id)
    }

    fn revoke_worker_binding(&self, worker_id: &str) -> Result<(), &'static str> {
        StationRuntimeControlClient::revoke_worker_binding(&self.normal, worker_id)
    }

    fn prepare_binding(
        &self,
        descriptor: BindingDescriptor,
        verified_session: VerifiedSession,
    ) -> Result<(), &'static str> {
        let (entered, release) = self.owner_client.hold_owner_for_test();
        entered
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "dev568_owner_barrier_not_entered")?;
        *self.release_owner.lock().unwrap() = Some(release);
        let result =
            StationRuntimeControlClient::prepare_binding(&self.short, descriptor, verified_session);
        assert_eq!(
            result,
            Err("station_runtime_binding_prepare_timeout"),
            "owner command must be enqueued before the bounded reply timeout"
        );
        if self.release_after_prepare_timeout {
            self.release_owner
                .lock()
                .unwrap()
                .take()
                .expect("clean compensation must own the Station barrier")
                .send(())
                .expect("release owner immediately after Prepare timeout");
        }
        result
    }

    fn worker_ready(
        &self,
        session_id: &str,
        process_identity: ProcessIdentity,
    ) -> Result<(), &'static str> {
        StationRuntimeControlClient::worker_ready(&self.normal, session_id, process_identity)
    }

    fn activate_binding(
        &self,
        session_id: &str,
    ) -> Result<TrustedWorkerIngressBinding, &'static str> {
        self.activate_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        StationRuntimeControlClient::activate_binding(&self.normal, session_id)
    }

    fn revoke_binding(&self, session_id: &str) -> Result<(), &'static str> {
        StationRuntimeControlClient::revoke_binding(&self.normal, session_id)
    }

    fn monotonic_now_ms(&self) -> Result<u64, &'static str> {
        StationRuntimeControlClient::monotonic_now_ms(&self.normal)
    }

    fn confirm_process_reaped(
        &self,
        session_id: &str,
        process_identity: ProcessIdentity,
    ) -> Result<(), &'static str> {
        StationRuntimeControlClient::confirm_process_reaped(
            &self.normal,
            session_id,
            process_identity,
        )
    }
}

fn dev568_ambiguous_prepare_timeout_case(release_after_prepare_timeout: bool) {
    use crate::host_generation_ledger::{LedgerInstanceKey, LedgerInstanceState};
    use crate::station_control_service::{
        HostStationRuntimeControlAdapter, StationMonotonicClock, StationRuntimeControlService,
    };
    use crate::station_runtime::StationRuntime;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let worker_path = crate::host_generation_ledger::test_worker_path();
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
    actual_prepared.spec.args.clear();

    let ledger_path = crate::host_generation_ledger::test_ledger_path("dev568-ambiguous-prepare");
    let descriptor_digest: [u8; 32] = Sha256::digest(b"descriptor-dev568").into();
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

    let mut runtime = StationRuntime::new(STATION, 12).unwrap();
    runtime.start().unwrap();
    let service =
        StationRuntimeControlService::start(runtime, StationMonotonicClock::new()).unwrap();
    let owner_client = service.client();
    let provisioning_adapter =
        HostStationRuntimeControlAdapter::new(owner_client.clone(), Duration::from_secs(2))
            .unwrap();
    let provision_calls = Arc::new(Mutex::new(Calls::default()));
    let provision_dependencies = HostControlProvisioningDeps {
        audit_chain: test_audit_chain(),
        operator_identity_store: crate::host_control::test_identity_store(),
        manifest_resolver: Box::new(Resolver(provision_calls.clone())),
        admission_authority: Box::new(Admission),
        handshake_authority: Arc::new(RejectingHandshakeAuthority),
        endpoint_manager: Box::new(HostPlatformEndpointAdapter::with_runtime_client(
            Box::new(EndpointManager {
                calls: provision_calls.clone(),
                committed: Mutex::new(Vec::new()),
            }),
            &provisioning_adapter,
        )),
        runtime_client: Box::new(provisioning_adapter),
        bacnet_point_write_slot: None,
    };
    provision(&mut table, &mut ledger, &provision_dependencies)
        .expect("real owner must admit the immutable Worker lane");

    let normal_adapter =
        HostStationRuntimeControlAdapter::new(owner_client.clone(), Duration::from_millis(100))
            .unwrap();
    let short_adapter =
        HostStationRuntimeControlAdapter::new(owner_client.clone(), Duration::from_millis(2))
            .unwrap();
    let activate_calls = Arc::new(AtomicUsize::new(0));
    let release_owner = Arc::new(Mutex::new(None));
    let _release_guard = Dev568OwnerReleaseGuard(release_owner.clone());
    let endpoint_calls = Arc::new(Mutex::new(Calls::default()));
    let endpoint_adapter = HostPlatformEndpointAdapter::with_runtime_client(
        Box::new(EndpointManager {
            calls: endpoint_calls.clone(),
            committed: Mutex::new(Vec::new()),
        }),
        &normal_adapter,
    );
    let dependencies = HostControlProvisioningDeps {
        audit_chain: test_audit_chain(),
        operator_identity_store: crate::host_control::test_identity_store(),
        manifest_resolver: Box::new(Resolver(Arc::new(Mutex::new(Calls::default())))),
        admission_authority: Box::new(Admission),
        handshake_authority: Arc::new(Dev568HandshakeAuthority),
        endpoint_manager: Box::new(endpoint_adapter),
        runtime_client: Box::new(Dev568OwnerTimeoutClient {
            normal: normal_adapter,
            short: short_adapter,
            owner_client: owner_client.clone(),
            release_owner: release_owner.clone(),
            activate_calls: activate_calls.clone(),
            release_after_prepare_timeout,
        }),
        bacnet_point_write_slot: None,
    };

    let mut supervisor = crate::WorkerSupervisor::new();
    let mut transaction = StagedStartDriverInstance::begin(
        &mut supervisor,
        &mut table,
        INSTALL.into(),
        PROJECT.into(),
        STATION.into(),
        INSTANCE.into(),
        "dev568-ambiguous-prepare".into(),
        HOST_CONTROL_MUTATION_VERSION,
        &dependencies,
        &mut ledger,
    )
    .expect("start real test Worker with deferred READY barrier");

    let ready_deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        supervisor.watchdog_tick();
        if supervisor.lifecycle_state(&worker_id()).unwrap() == crate::WorkerLifecycleState::Ready {
            break;
        }
        assert!(
            std::time::Instant::now() < ready_deadline,
            "real test Worker did not reach authenticated READY"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let response = transaction
        .advance(&mut supervisor, &mut table, &mut ledger, &dependencies)
        .expect("ambiguous PrepareBinding timeout must complete rollback");
    let response: Value = serde_json::from_slice(&response).expect("Host Control response");
    assert_eq!(response["ok"], false);
    assert_eq!(
        response["error"]["code"],
        if release_after_prepare_timeout {
            "driver_instance_runtime_binding_prepare_timeout"
        } else {
            "driver_instance_runtime_binding_prepare_timeout_quarantined"
        }
    );
    assert_eq!(
        supervisor.status(&worker_id()).unwrap().state,
        crate::WorkerState::Stopped,
        "STOP v1 + EOF + OS reap must complete before Host quarantine"
    );
    assert_eq!(
        activate_calls.load(Ordering::SeqCst),
        0,
        "activation must never run after ambiguous PrepareBinding timeout"
    );

    let process_identity = transaction
        .process_identity_for_test()
        .expect("authenticated READY process identity retained");
    let session_id = transaction
        .session_id_for_test()
        .expect("ambiguous session identity retained");
    assert!(transaction.binding_prepare_attempted_for_test());
    assert!(transaction.binding_prepare_uncertain_for_test());
    assert_eq!(
        table
            .get(INSTALL, PROJECT, STATION, INSTANCE)
            .unwrap()
            .state,
        if release_after_prepare_timeout {
            HostInstanceState::Prepared
        } else {
            HostInstanceState::Quarantined
        }
    );
    if !release_after_prepare_timeout {
        release_owner
            .lock()
            .unwrap()
            .take()
            .expect("quarantined compensation must release the Runtime owner")
            .send(())
            .expect("release owner before recovery-phase checks");
    }
    assert!(table
        .get(INSTALL, PROJECT, STATION, INSTANCE)
        .unwrap()
        .active_session
        .is_none());
    assert!(!table.endpoint_descriptor_attached(INSTALL, PROJECT, STATION, INSTANCE));
    assert_eq!(
        ledger.state(&ledger_key),
        Some(if release_after_prepare_timeout {
            LedgerInstanceState::Prepared
        } else {
            LedgerInstanceState::Quarantined
        })
    );

    {
        let endpoint_state = endpoint_calls.lock().unwrap();
        assert_eq!(endpoint_state.create, 0);
        assert_eq!(endpoint_state.commit, 0);
        assert_eq!(endpoint_state.cleanup, 0);
        assert_eq!(endpoint_state.disarm, 0);
        assert!(
            !endpoint_state.endpoint_armed,
            "HostPlatformEndpointAdapter must remain Disarmed"
        );
    }

    let recovery_adapter =
        HostStationRuntimeControlAdapter::new(owner_client.clone(), Duration::from_secs(2))
            .unwrap();
    let duplicate_attestation = Dev568HandshakeAuthority
        .attest_ready_session(
            &transaction.prepared_for_test().spec.expected_scope,
            transaction.prepared_for_test(),
            "artifact-dev568",
            transaction.runtime_epoch_for_test(),
            &process_identity,
        )
        .expect("recreate the same authenticated session context");
    let expected_session_id = duplicate_attestation.descriptor.session_id.clone();
    let worker_status = supervisor.status(&worker_id());
    let late_prepare_result = StationRuntimeControlClient::prepare_binding(
        &recovery_adapter,
        duplicate_attestation.descriptor,
        duplicate_attestation.verified_session,
    );
    assert!(
        late_prepare_result.is_err(),
        "the late Prepare must have been applied and retained by the owner until reap confirmation; \
         result={late_prepare_result:?}; \
         expected_session_id={expected_session_id:?}; \
         actual_session_id={session_id:?}; \
         process_identity={process_identity:?}; \
         runtime_epoch={}; \
         staged_start_phase={:?}; \
         worker_status={worker_status:?}",
        transaction.runtime_epoch_for_test(),
        transaction.staged_start_phase_for_test()
    );
    if !release_after_prepare_timeout {
        let reap_worker_status = supervisor.status(&worker_id());
        let reap_confirmation_result = StationRuntimeControlClient::confirm_process_reaped(
            &recovery_adapter,
            &session_id,
            process_identity.clone(),
        );
        assert!(
            reap_confirmation_result.is_ok(),
            "late prepared session must release only after exact OS reap confirmation; \
             result={reap_confirmation_result:?}; \
             session_id={session_id:?}; \
             process_identity={process_identity:?}; \
             runtime_epoch={}; \
             worker_status={reap_worker_status:?}",
            transaction.runtime_epoch_for_test()
        );
    } else {
        assert!(
            StationRuntimeControlClient::activate_binding(&recovery_adapter, &session_id).is_err(),
            "a fully compensated session must not be re-activated"
        );
    }
    assert!(owner_client
        .active_ingress_binding(worker_id(), Duration::from_secs(2))
        .unwrap()
        .is_none());
    assert_eq!(
        table
            .get(INSTALL, PROJECT, STATION, INSTANCE)
            .unwrap()
            .state,
        if release_after_prepare_timeout {
            HostInstanceState::Prepared
        } else {
            HostInstanceState::Quarantined
        },
        "late Runtime processing must not change Host rollback state"
    );

    service.shutdown().unwrap();
    drop(ledger);
    let reopened = HostGenerationLedger::open(&ledger_path).expect("cold reopen Host ledger");
    assert_eq!(
        reopened.state(&ledger_key),
        Some(LedgerInstanceState::Quarantined)
    );
    drop(reopened);
    crate::host_generation_ledger::remove_test_ledger(&ledger_path);
}

#[test]
fn dev568_ambiguous_prepare_timeout_compensates_to_prepared_with_live_runtime_owner() {
    dev568_ambiguous_prepare_timeout_case(true);
}

#[test]
fn dev568_ambiguous_prepare_timeout_quarantines_when_compensation_times_out() {
    dev568_ambiguous_prepare_timeout_case(false);
}

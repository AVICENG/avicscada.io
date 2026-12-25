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
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn confirmed_apdu_offset(packet: &[u8], packet_len: usize) -> usize {
    assert!(
        packet_len >= 6,
        "BACnet/IP packet must contain BVLC and NPDU headers"
    );
    assert_eq!(packet[4], 0x01, "BACnet NPDU version");
    let control = packet[5];
    assert_eq!(
        control & 0x80,
        0,
        "NPDU carries an application APDU, not a network message"
    );
    assert_eq!(control & 0x40, 0, "reserved NPDU control bit 6");
    assert_eq!(control & 0x10, 0, "reserved NPDU control bit 4");
    assert_eq!(control & 0x03, 0, "NPDU message priority must be normal");
    let mut offset = 6usize;
    // BACnet NPDU order is DNET/DLEN/DADR/Hop Count, then SNET/SLEN/SADR.
    if control & 0x20 != 0 {
        assert!(
            packet_len >= offset + 4,
            "DNET/DLEN/DADR/hop-count is truncated"
        );
        let destination_network = u16::from_be_bytes([packet[offset], packet[offset + 1]]);
        assert_ne!(
            destination_network, 0xffff,
            "DNET must not be global broadcast"
        );
        let destination_length = packet[offset + 2] as usize;
        assert!(
            destination_length <= 6,
            "BACnet destination MAC exceeds supported width"
        );
        assert!(
            packet_len >= offset + 3 + destination_length + 1,
            "DADR or hop-count is truncated"
        );
        offset += 3 + destination_length + 1;
    }
    if control & 0x08 != 0 {
        assert!(
            packet_len >= offset + 3,
            "SNET/SLEN/SADR source specifier is truncated"
        );
        let source_network = u16::from_be_bytes([packet[offset], packet[offset + 1]]);
        let source_length = packet[offset + 2] as usize;
        assert_eq!(source_network, 1, "Station source network identity");
        assert_eq!(
            source_length, 6,
            "BACnet/IP source MAC is IPv4 plus UDP port"
        );
        assert!(
            packet_len >= offset + 3 + source_length,
            "SADR source address is truncated"
        );
        offset += 3 + source_length;
    }
    offset
}

#[test]
fn confirmed_apdu_offset_handles_bacnet_npdu_destination_and_source_specifiers() {
    let mut packet = [0u8; 32];
    packet[0..4].copy_from_slice(&[0x81, 0x0a, 0x00, 0x1d]);
    packet[4] = 0x01;
    packet[5] = 0x2c; // DNET + SNET + expecting-reply.
    packet[6..9].copy_from_slice(&[0x00, 0x02, 0x06]);
    packet[9..15].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    packet[15] = 0xff; // Hop Count follows DADR.
    packet[16..19].copy_from_slice(&[0x00, 0x01, 0x06]);
    packet[19..25].copy_from_slice(&[7, 8, 9, 10, 11, 12]);
    packet[25..29].copy_from_slice(&[0x00, 0x05, 0x33, 0x01]);
    assert_eq!(confirmed_apdu_offset(&packet, 29), 25);
}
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
                "capabilities": ["point.read", "point.write", "diagnostics.read"]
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

#[cfg(target_os = "linux")]
#[test]
fn real_bacnet_c_worker_cov_udp_ack_is_committed_by_station_journal() {
    use avic_engineering_core::bacnet_server_contract::{
        BacnetExportObject, BacnetExportObjectType, BacnetObjectId, BacnetPointBinding,
        BacnetSegmentationSupport, BacnetServerDevice, BacnetServerValue,
    };
    use avic_engineering_core::bacnet_server_cov::{
        BacnetCovPropertyReference, BacnetCovSubscribeRequest, BacnetCovSubscriber,
    };
    use avic_engineering_core::bacnet_server_cov_publish::BacnetCovSourceSnapshot;
    use avic_engineering_core::bacnet_server_write::{BacnetWriteAuditEvent, BacnetWritePrincipal};
    use avic_system_runtime::bacnet_server_dispatch::BacnetServerRuntimeDispatcher;
    use avic_system_runtime::bacnet_server_rpc::BacnetServerRpcService;
    use avic_system_runtime::control_sync::BindingDescriptor;
    use avic_system_runtime::session_auth::{
        create_runtime_proof, verify_runtime_proof, SessionContext,
    };
    use avic_system_runtime::station_control_service::{
        HostStationRuntimeControlAdapter, StationMonotonicClock, StationRuntimeControlService,
    };
    use avic_system_runtime::station_runtime::StationRuntime;
    use avic_system_runtime::worker_contract::WorkerFrameKind;
    use avic_system_runtime::worker_uds::{PeerIdentity, WorkerUdsEndpoint};
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::net::UdpSocket;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    let Some(executable) = std::env::var_os("AVIC_BACNET_C_WORKER_PATH") else {
        eprintln!("skipped: AVIC_BACNET_C_WORKER_PATH is not set (BACnet CI sets it)");
        return;
    };
    let executable = PathBuf::from(executable);
    assert!(executable.is_absolute() && executable.is_file());

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("avic-bacnet-cov-e2e-{nonce}"));
    let workers = root.join("workers");
    std::fs::create_dir_all(&workers).unwrap();
    std::fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let worker_name = "avic-bacnet-c-worker";
    let trusted_executable = workers.join(worker_name);
    fs::copy(&executable, &trusted_executable).unwrap();
    fs::set_permissions(&trusted_executable, fs::Permissions::from_mode(0o500)).unwrap();
    fs::set_permissions(&workers, fs::Permissions::from_mode(0o500)).unwrap();
    let executable_sha256 = format!(
        "{:x}",
        Sha256::digest(fs::read(&trusted_executable).unwrap())
    );

    let route_probe = UdpSocket::bind(("0.0.0.0", 0)).unwrap();
    route_probe.connect(("192.0.2.1", 9)).unwrap();
    let local_ip = route_probe.local_addr().unwrap().ip();
    assert!(local_ip.is_ipv4() && !local_ip.is_loopback());
    let receiver = UdpSocket::bind((local_ip, 0)).unwrap();
    receiver
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let receiver_port = receiver.local_addr().unwrap().port();
    let local_port = UdpSocket::bind((local_ip, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let station_id = "station-bacnet-cov-e2e";
    let worker_id = "a1111111-b222-4333-8444-555555555555";
    let driver_id = "driver-bacnet-cov-e2e";
    let generation = 1u64;
    let journal_path = root.join("station-cov.wal");
    let endpoint_path = root.join("bacnet-worker.sock");

    let clock = StationMonotonicClock::new();
    let mut runtime = StationRuntime::new(station_id, generation).unwrap();
    runtime
        .attach_bacnet_cov_delivery_journal(&journal_path, clock.now_ms())
        .unwrap();
    runtime.start().unwrap();
    let subscriber = BacnetCovSubscriber {
        address: local_ip.to_string(),
        port: receiver_port,
        process_id: 90,
    };
    let object = BacnetObjectId {
        object_type: 2,
        instance: 90,
    };
    let property = BacnetCovPropertyReference::PRESENT_VALUE;
    let now = clock.now_ms();
    runtime
        .subscribe_bacnet_cov(
            BacnetCovSubscribeRequest {
                subscriber: subscriber.clone(),
                monitored_object: object,
                monitored_property: property,
                confirmed_notifications: true,
                lifetime_seconds: 120,
                cov_increment: None,
            },
            now,
        )
        .unwrap();
    assert_eq!(
        runtime
            .publish_bacnet_cov_source(
                &BacnetCovSourceSnapshot {
                    object,
                    property,
                    value: BacnetServerValue::Real(23.0),
                    source_revision: 1,
                    station_generation: generation,
                },
                now,
            )
            .unwrap(),
        1,
        "Station must queue the initial COV source revision for the active subscriber"
    );
    let preflight_lease = runtime
        .claim_next_bacnet_cov_delivery_any(now, 15_000)
        .unwrap()
        .expect("Station must make the initial COV candidate claimable");
    eprintln!(
        "Station COV preflight lease: {}",
        serde_json::to_string(&preflight_lease).unwrap()
    );
    runtime
        .complete_bacnet_cov_delivery(preflight_lease.delivery_id, now)
        .unwrap();
    assert_eq!(
        runtime
            .publish_bacnet_cov_source(
                &BacnetCovSourceSnapshot {
                    object,
                    property,
                    value: BacnetServerValue::Real(24.0),
                    source_revision: 2,
                    station_generation: generation,
                },
                now + 1,
            )
            .unwrap(),
        1,
        "Station must enqueue the next COV revision after committing the preflight baseline"
    );

    fn send_confirmed(
        client: &UdpSocket,
        target: SocketAddr,
        invoke_id: u8,
        service_choice: u8,
        service_request: &[u8],
    ) -> Vec<u8> {
        let apdu_length = 4 + service_request.len();
        let frame_length = 6 + apdu_length;
        let mut frame = vec![0u8; frame_length];
        frame[0] = 0x81;
        frame[1] = 0x0a;
        frame[2..4].copy_from_slice(&(frame_length as u16).to_be_bytes());
        frame[4] = 0x01;
        frame[5] = 0x04;
        frame[6] = 0x00;
        frame[7] = 0x05;
        frame[8] = invoke_id;
        frame[9] = service_choice;
        frame[10..].copy_from_slice(service_request);
        client.send_to(&frame, target).unwrap();
        let mut response = [0u8; 2048];
        let (length, source) = client.recv_from(&mut response).unwrap();
        assert_eq!(source, target, "response must come from the BACnet Worker");
        assert_eq!(&response[0..2], &[0x81, 0x0a]);
        assert_eq!(
            u16::from_be_bytes([response[2], response[3]]) as usize,
            length
        );
        assert_eq!(response[4], 0x01);
        let apdu_offset = confirmed_apdu_offset(&response, length);
        eprintln!(
            "BACnet confirmed response: control={:02x} apdu_offset={} raw={:02x?}",
            response[5],
            apdu_offset,
            &response[..length]
        );
        response[apdu_offset..length].to_vec()
    }

    fn read_present_value(client: &UdpSocket, target: SocketAddr, invoke_id: u8) -> f32 {
        let object_id = (1u32 << 22) | 90u32; // Analog Output, instance 90.
        let mut request = vec![0x0c];
        request.extend_from_slice(&object_id.to_be_bytes());
        request.extend_from_slice(&[0x19, 85]); // Present_Value.
        let response = send_confirmed(client, target, invoke_id, 12, &request);
        assert_eq!(
            response[0], 0x30,
            "ReadProperty must return ComplexACK; response APDU={response:02x?}"
        );
        assert_eq!(response[1], invoke_id);
        assert_eq!(response[2], 12);
        let offset = response
            .windows(5)
            .position(|window| window[0] == 0x44)
            .expect("ReadProperty response must contain application REAL");
        f32::from_be_bytes(response[offset + 1..offset + 5].try_into().unwrap())
    }

    let mut server_device = BacnetServerDevice {
        device_instance: 1234,
        object_name: "AVIC BACnet Server".into(),
        vendor_identifier: 999,
        vendor_name: "AVIC".into(),
        model_name: "Station".into(),
        firmware_revision: "1".into(),
        application_software_version: "1".into(),
        protocol_revision: 24,
        max_apdu_length_accepted: 1476,
        segmentation_supported: BacnetSegmentationSupport::None,
        export_table: Default::default(),
        auxiliary_objects: Default::default(),
        export_folders: Default::default(),
        file_descriptors: Default::default(),
        notification_classes: Default::default(),
        event_enrollments: Default::default(),
        calendars: Default::default(),
        schedule_exports: Default::default(),
        history_exports: Default::default(),
    };
    let exported_object = BacnetExportObject::new(
        BacnetObjectId {
            object_type: 1,
            instance: 90,
        },
        BacnetExportObjectType::AnalogOutput,
        "ao-90".into(),
        BacnetPointBinding {
            station_id: station_id.into(),
            point_id: "ahu.ao90".into(),
            generation,
        },
        BacnetServerValue::Real(23.0),
    )
    .unwrap();
    server_device.export_table.insert(exported_object).unwrap();

    let durable_journal_path = root.join("bacnet-server-write-audit.jsonl");
    let durable_journal = Arc::new(Mutex::new(
        OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&durable_journal_path)
            .unwrap(),
    ));
    let committed_model = Arc::new(Mutex::new(None::<BacnetServerDevice>));
    let committed_audit = Arc::new(Mutex::new(Vec::<BacnetWriteAuditEvent>::new()));
    let simulated_controller_value = Arc::new(Mutex::new(BacnetServerValue::Real(23.0)));
    let controller_write_count = Arc::new(AtomicUsize::new(0));
    let dispatcher = BacnetServerRuntimeDispatcher::new(
        server_device,
        {
            let station_id = station_id.to_owned();
            move |request, binding| {
                Ok(BacnetWritePrincipal {
                    principal_id: "integration-admin".to_owned(),
                    station_id: station_id.clone(),
                    expected_station_generation: request.station_generation,
                    lease_epoch: binding.epoch(),
                })
            }
        },
        |principal, _request| {
            if principal.principal_id == "integration-admin" {
                Ok(())
            } else {
                Err("untrusted integration principal".to_owned())
            }
        },
        |authorization| {
            if authorization.priority.0 == 16 && authorization.point_id == "ahu.ao90" {
                Ok(())
            } else {
                Err("BACnet WriteProperty authorization rejected".to_owned())
            }
        },
        {
            let journal = Arc::clone(&durable_journal);
            let model = Arc::clone(&committed_model);
            let audit = Arc::clone(&committed_audit);
            move |candidate, events| {
                let audit_rows = events
                    .iter()
                    .map(|event| {
                        json!({
                            "principal_id": &event.principal_id,
                            "station_id": &event.station_id,
                            "station_generation": event.station_generation,
                            "lease_epoch": event.lease_epoch,
                            "object": event.object,
                            "point_id": &event.point_id,
                            "property_id": event.property_id,
                            "priority": event.priority.0,
                            "requested_value": &event.requested_value,
                            "previous_value": &event.previous_value,
                            "resulting_value": &event.resulting_value,
                            "resulting_revision": event.resulting_revision
                        })
                    })
                    .collect::<Vec<_>>();
                let record = json!({"model": candidate, "audit": audit_rows});
                let bytes = serde_json::to_vec(&record)
                    .map_err(|error| format!("serialize BACnet Server commit: {error}"))?;
                let mut journal = journal
                    .lock()
                    .map_err(|_| "BACnet Server durable journal lock poisoned".to_owned())?;
                journal
                    .write_all(&bytes)
                    .and_then(|_| journal.write_all(b"\n"))
                    .and_then(|_| journal.sync_all())
                    .map_err(|error| format!("persist BACnet Server model/audit: {error}"))?;
                *model
                    .lock()
                    .map_err(|_| "committed model lock poisoned".to_owned())? =
                    Some(candidate.clone());
                *audit
                    .lock()
                    .map_err(|_| "committed audit lock poisoned".to_owned())? = events.to_vec();
                Ok(())
            }
        },
    )
    .with_binding_peer_authorizer({
        let expected_worker = worker_id.to_owned();
        move |principal, request, binding, objects| {
            let expected_object = BacnetObjectId {
                object_type: 1,
                instance: 90,
            };
            if principal.principal_id != "integration-admin"
                || principal.station_id != station_id
                || binding.worker_id() != expected_worker
                || binding.generation() != generation
                || binding.epoch() != request.worker_epoch
                || request.station_generation != generation
                || !matches!(
                    request.service,
                    BacnetServerRpcService::ReadProperty | BacnetServerRpcService::WriteProperty
                )
                || objects.len() != 1
                || objects.first() != Some(&expected_object)
            {
                return Err("BACnet integration peer/object binding rejected".to_owned());
            }
            Ok(())
        }
    })
    .with_point_write_dispatcher({
        let controller_value = Arc::clone(&simulated_controller_value);
        let write_count = Arc::clone(&controller_write_count);
        move |_runtime, _binding, request, candidate, events, principal| {
            if request.service != BacnetServerRpcService::WriteProperty
                || principal.principal_id != "integration-admin"
                || events.len() != 1
            {
                return Err("test controller command admission rejected".to_owned());
            }
            let event = &events[0];
            let requested = event.requested_value.clone();
            *controller_value
                .lock()
                .map_err(|_| "test controller value lock poisoned".to_owned())? = requested.clone();
            let readback = controller_value
                .lock()
                .map_err(|_| "test controller value lock poisoned".to_owned())?
                .clone();
            let exported = candidate
                .export_table
                .get(event.object)
                .map_err(|_| "candidate BACnet export object missing".to_owned())?;
            if readback != requested || exported.present_value != readback {
                return Err("test controller independent readback mismatch".to_owned());
            }
            write_count.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
    });
    let service = StationRuntimeControlService::start_with_bacnet_server_dispatcher(
        runtime,
        clock,
        Box::new(dispatcher),
    )
    .unwrap();
    let adapter =
        HostStationRuntimeControlAdapter::new(service.client(), Duration::from_secs(3)).unwrap();

    let mut supervisor = WorkerSupervisor::new();
    let spec = WorkerSpec {
        id: worker_id.to_owned(),
        executable: trusted_executable.clone(),
        expected_executable_sha256: executable_sha256.clone(),
        expected_scope: WorkerScope {
            installation_id: "install-bacnet-cov-e2e".into(),
            project_id: "project-bacnet-cov-e2e".into(),
            station_id: station_id.into(),
            driver_instance_id: driver_id.into(),
            worker_id: worker_id.into(),
        },
        expected_identity: WorkerIdentity {
            worker_id: worker_id.into(),
            driver_id: "bacnet-ip".into(),
            package_version: "0.1.0".into(),
            package_sha256: "a".repeat(64),
            executable_sha256: executable_sha256.clone(),
            ipc_contract_version: "1.0".into(),
            capabilities: [
                "point.read",
                "point.write",
                "point.poll_batch",
                "history.read",
                "schedule.discover",
                "schedule.details.read",
                "schedule.calendar.read",
                "diagnostics.read",
                "cov.client.subscription",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        },
        args: Vec::new(),
        initial_config: Some(json!({})),
        restart: RestartPolicy {
            max_restarts: 0,
            initial_backoff: Duration::from_millis(20),
            maximum_backoff: Duration::from_millis(40),
        },
    };
    supervisor
        .start_deferred(spec)
        .expect("spawn actual BACnet C Worker at READY");
    let ready_deadline = Instant::now() + Duration::from_secs(8);
    loop {
        supervisor.watchdog_tick();
        if supervisor.status(worker_id).unwrap().state == WorkerState::Ready {
            break;
        }
        assert!(
            Instant::now() < ready_deadline,
            "C Worker did not reach READY"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let process_identity = supervisor.ready_process_identity(worker_id).unwrap();
    let epoch = supervisor.generation(worker_id).unwrap();
    assert_eq!(epoch, 1, "first Supervisor process epoch");

    let context = SessionContext {
        station_id: station_id.into(),
        worker_id: worker_id.into(),
        driver_instance_id: driver_id.into(),
        artifact_id: "artifact-bacnet-cov-e2e".into(),
        generation,
        epoch,
        session_id: format!("session-bacnet-cov-{nonce}"),
        lease_id: format!("lease-bacnet-cov-{nonce}"),
        control_revision: 1,
        protocol_version: 1,
    };
    let capability_digest = [0x55; 32];
    let descriptor = BindingDescriptor {
        station_id: context.station_id.clone(),
        worker_id: context.worker_id.clone(),
        driver_instance_id: context.driver_instance_id.clone(),
        artifact_id: context.artifact_id.clone(),
        capability_digest,
        generation: context.generation,
        epoch: context.epoch,
        session_id: context.session_id.clone(),
        lease_id: context.lease_id.clone(),
        control_revision: context.control_revision,
        protocol_version: context.protocol_version,
        lease_duration_ms: 30_000,
    };
    let proof = create_runtime_proof(
        "service-test-key-v1",
        &[0x6a; 32],
        &context,
        &[0x11; 32],
        &[0x22; 32],
    )
    .unwrap();
    let verified = verify_runtime_proof(
        "service-test-key-v1",
        &[0x6a; 32],
        &context,
        &[0x11; 32],
        &[0x22; 32],
        &proof,
    )
    .unwrap();
    avic_system_runtime::host_control::StationRuntimeControlClient::prepare_binding(
        &adapter, descriptor, verified,
    )
    .unwrap();
    avic_system_runtime::host_control::StationRuntimeControlClient::worker_ready(
        &adapter,
        &context.session_id,
        process_identity.clone(),
    )
    .unwrap();
    let binding = avic_system_runtime::host_control::StationRuntimeControlClient::activate_binding(
        &adapter,
        &context.session_id,
    )
    .unwrap();
    let endpoint_identity = binding.endpoint_identity();

    let uid = unsafe { libc::geteuid() };
    let gid = unsafe { libc::getegid() };
    let endpoint = WorkerUdsEndpoint::bind(
        &endpoint_path,
        worker_id,
        "trusted:bacnet-cov-e2e",
        PeerIdentity {
            pid: process_identity.pid,
            uid,
            gid,
        },
        generation,
        Duration::from_millis(150),
    )
    .unwrap();
    let dispatched = Arc::new(AtomicUsize::new(0));
    let stop_endpoint = Arc::new(AtomicBool::new(false));
    let thread_stop = stop_endpoint.clone();
    let thread_dispatched = dispatched.clone();
    let endpoint_client = service.client();
    let endpoint_thread = thread::spawn(move || {
        while !thread_stop.load(Ordering::Acquire) {
            match endpoint.receive_and_dispatch(
                &endpoint_client,
                &endpoint_identity,
                0,
                0,
                Duration::from_secs(3),
            ) {
                Ok((_, header, count)) => {
                    if header.kind == WorkerFrameKind::AppRequest2 && count == 1 {
                        let observed = thread_dispatched.fetch_add(1, Ordering::AcqRel) + 1;
                        if observed <= 4 {
                            eprintln!(
                                "Station accepted COV Worker RPC: kind={:?} count={count}",
                                header.kind
                            );
                        }
                    } else {
                        eprintln!(
                            "Station UDS received non-COV frame: kind={:?} count={count}",
                            header.kind
                        );
                    }
                }
                Err(avic_system_runtime::worker_uds::WorkerUdsError::AcceptTimeout) => {}
                Err(error) => {
                    eprintln!("COV Worker UDS dispatch error: {error:?}");
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    });

    let config = json!({
        "protocol": "bacnet-ip",
        "host": local_ip.to_string(),
        "port": 47808,
        "local_port": local_port,
        "network_number": 1,
        "device_instance": 1234,
        "timeout_ms": 1000,
        "data_plane": {
            "endpoint": endpoint_path.to_string_lossy(),
            "expected_server_pid": std::process::id(),
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": worker_id,
            "generation": generation,
            "runtime_generation": epoch,
            "epoch": epoch,
            "session_id": context.session_id,
            "expected_server_uid": uid,
            "expected_server_gid": gid
        },
        "point_bindings": [
            {
                "device_instance": 1234,
                "object_type": 2,
                "object_instance": 90,
                "property_id": 85,
                "point_id": "cov.e2e.present_value"
            },
            {
                "device_instance": 1234,
                "object_type": 1,
                "object_instance": 90,
                "property_id": 85,
                "point_id": "ahu.ao90"
            }
        ]
    });
    supervisor
        .inject_config_before_configure(worker_id, config)
        .unwrap();
    supervisor.resume_startup(worker_id).unwrap();
    let running_deadline = Instant::now() + Duration::from_secs(8);
    loop {
        supervisor.watchdog_tick();
        if supervisor.status(worker_id).unwrap().state == WorkerState::Running {
            break;
        }
        assert!(
            Instant::now() < running_deadline,
            "C Worker failed CONFIGURE/START: worker_status={:?}",
            supervisor.status(worker_id)
        );
        thread::sleep(Duration::from_millis(5));
    }

    let mut packet = [0u8; 2048];
    let (packet_len, worker_addr) = match receiver.recv_from(&mut packet) {
        Ok(value) => value,
        Err(error) => panic!(
            "actual C Worker must send confirmed COV Notification over BACnet/IP UDP; dispatched_cov_rpcs={}; worker_status={:?}; receive_error={error:?}",
            dispatched.load(Ordering::Acquire),
            supervisor.status(worker_id)
        ),
    };
    assert!(packet_len >= 10);
    assert_eq!(
        &packet[0..2],
        &[0x81, 0x0a],
        "BACnet/IP BVLC Original-Unicast-NPDU"
    );
    assert_eq!(
        u16::from_be_bytes([packet[2], packet[3]]) as usize,
        packet_len
    );
    let apdu_offset = confirmed_apdu_offset(&packet, packet_len);
    assert_eq!(packet[apdu_offset] & 0xf0, 0x00, "Confirmed Request APDU");
    let invoke_id = packet[apdu_offset + 2];
    let service_choice = packet[apdu_offset + 3];
    assert_eq!(
        service_choice, 1,
        "Confirmed COV Notification service choice"
    );

    let ack = [
        0x81,
        0x0a,
        0x00,
        0x09,
        0x01,
        0x00,
        0x20,
        invoke_id,
        service_choice,
    ];
    receiver.send_to(&ack, worker_addr).unwrap();

    let settlement_deadline = Instant::now() + Duration::from_secs(8);
    while dispatched.load(Ordering::Acquire) < 2 {
        assert!(
            Instant::now() < settlement_deadline,
            "expected Station claim and post-SimpleACK completion RPC; dispatched={}",
            dispatched.load(Ordering::Acquire)
        );
        thread::sleep(Duration::from_millis(10));
    }

    // Exercise the real inbound APDU path: BACnet/IP UDP -> C APDU handler
    // -> authenticated Worker UDS -> Station owner dispatcher -> C ACK encoder.
    let bacnet_client = UdpSocket::bind((local_ip, 0)).unwrap();
    bacnet_client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let worker_address = SocketAddr::new(local_ip, local_port);
    assert!((read_present_value(&bacnet_client, worker_address, 41) - 23.0).abs() < 0.001);

    // This fixture intentionally has no Station CommandAuthorityStore or
    // HostControl client. The owner must reject physical writes rather than
    // falling back to the legacy in-dispatch callback or ACKing a model-only
    // mutation. A separate authorized Host/Station E2E must cover successful
    // WriteProperty and independent controller readback.
    let object_id = (1u32 << 22) | 90u32;
    let mut write_request = vec![0x0c];
    write_request.extend_from_slice(&object_id.to_be_bytes());
    write_request.extend_from_slice(&[0x19, 85, 0x3e, 0x44]);
    write_request.extend_from_slice(&42.5f32.to_be_bytes());
    write_request.extend_from_slice(&[0x3f, 0x49, 16]); // Priority 16.
    let write_response = send_confirmed(&bacnet_client, worker_address, 42, 15, &write_request);
    assert_eq!(
        &write_response[..3],
        &[0x71, 42, 0],
        "WriteProperty without Station command authority must fail closed"
    );
    assert!((read_present_value(&bacnet_client, worker_address, 43) - 23.0).abs() < 0.001);
    assert!(committed_model.lock().unwrap().is_none());
    assert!(committed_audit.lock().unwrap().is_empty());
    assert_eq!(
        *simulated_controller_value.lock().unwrap(),
        BacnetServerValue::Real(23.0)
    );
    assert_eq!(controller_write_count.load(Ordering::Acquire), 0);
    assert!(
        !durable_journal_path.exists() || fs::metadata(&durable_journal_path).unwrap().len() == 0
    );

    supervisor.stop(worker_id).expect("stop actual C Worker");
    stop_endpoint.store(true, Ordering::Release);
    endpoint_thread.join().unwrap();
    avic_system_runtime::host_control::StationRuntimeControlClient::revoke_binding(
        &adapter,
        &context.session_id,
    )
    .unwrap();
    avic_system_runtime::host_control::StationRuntimeControlClient::confirm_process_reaped(
        &adapter,
        &context.session_id,
        process_identity,
    )
    .unwrap();
    service.shutdown().unwrap();

    let recovery_clock = StationMonotonicClock::new();
    let recovery_now = recovery_clock.now_ms();
    let mut recovered = StationRuntime::new(station_id, generation).unwrap();
    recovered
        .attach_bacnet_cov_delivery_journal(&journal_path, recovery_now)
        .unwrap();
    recovered.start().unwrap();
    thread::sleep(Duration::from_millis(40));
    assert!(
        recovered.claim_next_bacnet_cov_delivery(&subscriber, recovery_clock.now_ms(), 50).unwrap().is_none(),
        "a recovered Station must have no queued or in-flight COV delivery after durable SimpleACK settlement"
    );

    fs::set_permissions(&trusted_executable, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&workers, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_dir_all(&root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn real_bacnet_c_worker_cov_crash_before_ack_requeues_station_lease() {
    use avic_engineering_core::bacnet_server_contract::{
        BacnetExportObject, BacnetExportObjectType, BacnetObjectId, BacnetPointBinding,
        BacnetSegmentationSupport, BacnetServerDevice, BacnetServerValue,
    };
    use avic_engineering_core::bacnet_server_cov::{
        BacnetCovPropertyReference, BacnetCovSubscribeRequest, BacnetCovSubscriber,
    };
    use avic_engineering_core::bacnet_server_cov_publish::BacnetCovSourceSnapshot;
    use avic_engineering_core::bacnet_server_write::{BacnetWriteAuditEvent, BacnetWritePrincipal};
    use avic_system_runtime::bacnet_server_dispatch::BacnetServerRuntimeDispatcher;
    use avic_system_runtime::bacnet_server_rpc::BacnetServerRpcService;
    use avic_system_runtime::control_sync::BindingDescriptor;
    use avic_system_runtime::session_auth::{
        create_runtime_proof, verify_runtime_proof, SessionContext,
    };
    use avic_system_runtime::station_control_service::{
        HostStationRuntimeControlAdapter, StationMonotonicClock, StationRuntimeControlService,
    };
    use avic_system_runtime::station_runtime::StationRuntime;
    use avic_system_runtime::worker_contract::WorkerFrameKind;
    use avic_system_runtime::worker_uds::{PeerIdentity, WorkerUdsEndpoint};
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::net::UdpSocket;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    let Some(executable) = std::env::var_os("AVIC_BACNET_C_WORKER_PATH") else {
        eprintln!("skipped: AVIC_BACNET_C_WORKER_PATH is not set (BACnet CI sets it)");
        return;
    };
    let executable = PathBuf::from(executable);
    assert!(executable.is_absolute() && executable.is_file());

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("avic-bacnet-cov-e2e-{nonce}"));
    let workers = root.join("workers");
    std::fs::create_dir_all(&workers).unwrap();
    std::fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let worker_name = "avic-bacnet-c-worker";
    let trusted_executable = workers.join(worker_name);
    fs::copy(&executable, &trusted_executable).unwrap();
    fs::set_permissions(&trusted_executable, fs::Permissions::from_mode(0o500)).unwrap();
    fs::set_permissions(&workers, fs::Permissions::from_mode(0o500)).unwrap();
    let executable_sha256 = format!(
        "{:x}",
        Sha256::digest(fs::read(&trusted_executable).unwrap())
    );

    let route_probe = UdpSocket::bind(("0.0.0.0", 0)).unwrap();
    route_probe.connect(("192.0.2.1", 9)).unwrap();
    let local_ip = route_probe.local_addr().unwrap().ip();
    assert!(local_ip.is_ipv4() && !local_ip.is_loopback());
    let receiver = UdpSocket::bind((local_ip, 0)).unwrap();
    receiver
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let receiver_port = receiver.local_addr().unwrap().port();
    let local_port = UdpSocket::bind((local_ip, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let station_id = "station-bacnet-cov-e2e";
    let worker_id = "a1111111-b222-4333-8444-555555555555";
    let driver_id = "driver-bacnet-cov-e2e";
    let generation = 1u64;
    let journal_path = root.join("station-cov.wal");
    let endpoint_path = root.join("bacnet-worker.sock");

    let clock = StationMonotonicClock::new();
    let mut runtime = StationRuntime::new(station_id, generation).unwrap();
    runtime
        .attach_bacnet_cov_delivery_journal(&journal_path, clock.now_ms())
        .unwrap();
    runtime.start().unwrap();
    let subscriber = BacnetCovSubscriber {
        address: local_ip.to_string(),
        port: receiver_port,
        process_id: 90,
    };
    let object = BacnetObjectId {
        object_type: 2,
        instance: 90,
    };
    let property = BacnetCovPropertyReference::PRESENT_VALUE;
    let now = clock.now_ms();
    runtime
        .subscribe_bacnet_cov(
            BacnetCovSubscribeRequest {
                subscriber: subscriber.clone(),
                monitored_object: object,
                monitored_property: property,
                confirmed_notifications: true,
                lifetime_seconds: 120,
                cov_increment: None,
            },
            now,
        )
        .unwrap();
    assert_eq!(
        runtime
            .publish_bacnet_cov_source(
                &BacnetCovSourceSnapshot {
                    object,
                    property,
                    value: BacnetServerValue::Real(23.0),
                    source_revision: 1,
                    station_generation: generation,
                },
                now,
            )
            .unwrap(),
        1,
        "Station must queue the initial COV source revision for the active subscriber"
    );
    let preflight_lease = runtime
        .claim_next_bacnet_cov_delivery_any(now, 15_000)
        .unwrap()
        .expect("Station must make the initial COV candidate claimable");
    eprintln!(
        "Station COV preflight lease: {}",
        serde_json::to_string(&preflight_lease).unwrap()
    );
    runtime
        .complete_bacnet_cov_delivery(preflight_lease.delivery_id, now)
        .unwrap();
    assert_eq!(
        runtime
            .publish_bacnet_cov_source(
                &BacnetCovSourceSnapshot {
                    object,
                    property,
                    value: BacnetServerValue::Real(24.0),
                    source_revision: 2,
                    station_generation: generation,
                },
                now + 1,
            )
            .unwrap(),
        1,
        "Station must enqueue the next COV revision after committing the preflight baseline"
    );

    let mut server_device = BacnetServerDevice {
        device_instance: 1234,
        object_name: "AVIC BACnet Server".into(),
        vendor_identifier: 999,
        vendor_name: "AVIC".into(),
        model_name: "Station".into(),
        firmware_revision: "1".into(),
        application_software_version: "1".into(),
        protocol_revision: 24,
        max_apdu_length_accepted: 1476,
        segmentation_supported: BacnetSegmentationSupport::None,
        export_table: Default::default(),
        auxiliary_objects: Default::default(),
        export_folders: Default::default(),
        file_descriptors: Default::default(),
        notification_classes: Default::default(),
        event_enrollments: Default::default(),
        calendars: Default::default(),
        schedule_exports: Default::default(),
        history_exports: Default::default(),
    };
    let exported_object = BacnetExportObject::new(
        BacnetObjectId {
            object_type: 1,
            instance: 90,
        },
        BacnetExportObjectType::AnalogOutput,
        "ao-90".into(),
        BacnetPointBinding {
            station_id: station_id.into(),
            point_id: "ahu.ao90".into(),
            generation,
        },
        BacnetServerValue::Real(23.0),
    )
    .unwrap();
    server_device.export_table.insert(exported_object).unwrap();

    let durable_journal_path = root.join("bacnet-server-write-audit.jsonl");
    let durable_journal = Arc::new(Mutex::new(
        OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&durable_journal_path)
            .unwrap(),
    ));
    let committed_model = Arc::new(Mutex::new(None::<BacnetServerDevice>));
    let committed_audit = Arc::new(Mutex::new(Vec::<BacnetWriteAuditEvent>::new()));
    let simulated_controller_value = Arc::new(Mutex::new(BacnetServerValue::Real(23.0)));
    let controller_write_count = Arc::new(AtomicUsize::new(0));
    let dispatcher = BacnetServerRuntimeDispatcher::new(
        server_device,
        {
            let station_id = station_id.to_owned();
            move |request, binding| {
                Ok(BacnetWritePrincipal {
                    principal_id: "integration-admin".to_owned(),
                    station_id: station_id.clone(),
                    expected_station_generation: request.station_generation,
                    lease_epoch: binding.epoch(),
                })
            }
        },
        |principal, _request| {
            if principal.principal_id == "integration-admin" {
                Ok(())
            } else {
                Err("untrusted integration principal".to_owned())
            }
        },
        |authorization| {
            if authorization.priority.0 == 16 && authorization.point_id == "ahu.ao90" {
                Ok(())
            } else {
                Err("BACnet WriteProperty authorization rejected".to_owned())
            }
        },
        {
            let journal = Arc::clone(&durable_journal);
            let model = Arc::clone(&committed_model);
            let audit = Arc::clone(&committed_audit);
            move |candidate, events| {
                let audit_rows = events
                    .iter()
                    .map(|event| {
                        json!({
                            "principal_id": &event.principal_id,
                            "station_id": &event.station_id,
                            "station_generation": event.station_generation,
                            "lease_epoch": event.lease_epoch,
                            "object": event.object,
                            "point_id": &event.point_id,
                            "property_id": event.property_id,
                            "priority": event.priority.0,
                            "requested_value": &event.requested_value,
                            "previous_value": &event.previous_value,
                            "resulting_value": &event.resulting_value,
                            "resulting_revision": event.resulting_revision
                        })
                    })
                    .collect::<Vec<_>>();
                let record = json!({"model": candidate, "audit": audit_rows});
                let bytes = serde_json::to_vec(&record)
                    .map_err(|error| format!("serialize BACnet Server commit: {error}"))?;
                let mut journal = journal
                    .lock()
                    .map_err(|_| "BACnet Server durable journal lock poisoned".to_owned())?;
                journal
                    .write_all(&bytes)
                    .and_then(|_| journal.write_all(b"\n"))
                    .and_then(|_| journal.sync_all())
                    .map_err(|error| format!("persist BACnet Server model/audit: {error}"))?;
                *model
                    .lock()
                    .map_err(|_| "committed model lock poisoned".to_owned())? =
                    Some(candidate.clone());
                *audit
                    .lock()
                    .map_err(|_| "committed audit lock poisoned".to_owned())? = events.to_vec();
                Ok(())
            }
        },
    )
    .with_binding_peer_authorizer({
        let expected_worker = worker_id.to_owned();
        move |principal, request, binding, objects| {
            let expected_object = BacnetObjectId {
                object_type: 1,
                instance: 90,
            };
            if principal.principal_id != "integration-admin"
                || principal.station_id != station_id
                || binding.worker_id() != expected_worker
                || binding.generation() != generation
                || binding.epoch() != request.worker_epoch
                || request.station_generation != generation
                || !matches!(
                    request.service,
                    BacnetServerRpcService::ReadProperty | BacnetServerRpcService::WriteProperty
                )
                || objects.len() != 1
                || objects.first() != Some(&expected_object)
            {
                return Err("BACnet integration peer/object binding rejected".to_owned());
            }
            Ok(())
        }
    })
    .with_point_write_dispatcher({
        let controller_value = Arc::clone(&simulated_controller_value);
        let write_count = Arc::clone(&controller_write_count);
        move |_runtime, _binding, request, candidate, events, principal| {
            if request.service != BacnetServerRpcService::WriteProperty
                || principal.principal_id != "integration-admin"
                || events.len() != 1
            {
                return Err("test controller command admission rejected".to_owned());
            }
            let event = &events[0];
            let requested = event.requested_value.clone();
            *controller_value
                .lock()
                .map_err(|_| "test controller value lock poisoned".to_owned())? = requested.clone();
            let readback = controller_value
                .lock()
                .map_err(|_| "test controller value lock poisoned".to_owned())?
                .clone();
            let exported = candidate
                .export_table
                .get(event.object)
                .map_err(|_| "candidate BACnet export object missing".to_owned())?;
            if readback != requested || exported.present_value != readback {
                return Err("test controller independent readback mismatch".to_owned());
            }
            write_count.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
    });
    let service = StationRuntimeControlService::start_with_bacnet_server_dispatcher(
        runtime,
        clock,
        Box::new(dispatcher),
    )
    .unwrap();
    let adapter =
        HostStationRuntimeControlAdapter::new(service.client(), Duration::from_secs(3)).unwrap();

    let mut supervisor = WorkerSupervisor::new();
    let spec = WorkerSpec {
        id: worker_id.to_owned(),
        executable: trusted_executable.clone(),
        expected_executable_sha256: executable_sha256.clone(),
        expected_scope: WorkerScope {
            installation_id: "install-bacnet-cov-e2e".into(),
            project_id: "project-bacnet-cov-e2e".into(),
            station_id: station_id.into(),
            driver_instance_id: driver_id.into(),
            worker_id: worker_id.into(),
        },
        expected_identity: WorkerIdentity {
            worker_id: worker_id.into(),
            driver_id: "bacnet-ip".into(),
            package_version: "0.1.0".into(),
            package_sha256: "a".repeat(64),
            executable_sha256: executable_sha256.clone(),
            ipc_contract_version: "1.0".into(),
            capabilities: [
                "point.read",
                "point.write",
                "point.poll_batch",
                "history.read",
                "schedule.discover",
                "schedule.details.read",
                "schedule.calendar.read",
                "diagnostics.read",
                "cov.client.subscription",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        },
        args: Vec::new(),
        initial_config: Some(json!({})),
        restart: RestartPolicy {
            max_restarts: 0,
            initial_backoff: Duration::from_millis(20),
            maximum_backoff: Duration::from_millis(40),
        },
    };
    supervisor
        .start_deferred(spec)
        .expect("spawn actual BACnet C Worker at READY");
    let ready_deadline = Instant::now() + Duration::from_secs(8);
    loop {
        supervisor.watchdog_tick();
        if supervisor.status(worker_id).unwrap().state == WorkerState::Ready {
            break;
        }
        assert!(
            Instant::now() < ready_deadline,
            "C Worker did not reach READY"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let process_identity = supervisor.ready_process_identity(worker_id).unwrap();
    let epoch = supervisor.generation(worker_id).unwrap();
    assert_eq!(epoch, 1, "first Supervisor process epoch");

    let context = SessionContext {
        station_id: station_id.into(),
        worker_id: worker_id.into(),
        driver_instance_id: driver_id.into(),
        artifact_id: "artifact-bacnet-cov-e2e".into(),
        generation,
        epoch,
        session_id: format!("session-bacnet-cov-{nonce}"),
        lease_id: format!("lease-bacnet-cov-{nonce}"),
        control_revision: 1,
        protocol_version: 1,
    };
    let capability_digest = [0x55; 32];
    let descriptor = BindingDescriptor {
        station_id: context.station_id.clone(),
        worker_id: context.worker_id.clone(),
        driver_instance_id: context.driver_instance_id.clone(),
        artifact_id: context.artifact_id.clone(),
        capability_digest,
        generation: context.generation,
        epoch: context.epoch,
        session_id: context.session_id.clone(),
        lease_id: context.lease_id.clone(),
        control_revision: context.control_revision,
        protocol_version: context.protocol_version,
        lease_duration_ms: 30_000,
    };
    let proof = create_runtime_proof(
        "service-test-key-v1",
        &[0x6a; 32],
        &context,
        &[0x11; 32],
        &[0x22; 32],
    )
    .unwrap();
    let verified = verify_runtime_proof(
        "service-test-key-v1",
        &[0x6a; 32],
        &context,
        &[0x11; 32],
        &[0x22; 32],
        &proof,
    )
    .unwrap();
    avic_system_runtime::host_control::StationRuntimeControlClient::prepare_binding(
        &adapter, descriptor, verified,
    )
    .unwrap();
    avic_system_runtime::host_control::StationRuntimeControlClient::worker_ready(
        &adapter,
        &context.session_id,
        process_identity.clone(),
    )
    .unwrap();
    let binding = avic_system_runtime::host_control::StationRuntimeControlClient::activate_binding(
        &adapter,
        &context.session_id,
    )
    .unwrap();
    let endpoint_identity = binding.endpoint_identity();

    let uid = unsafe { libc::geteuid() };
    let gid = unsafe { libc::getegid() };
    let endpoint = WorkerUdsEndpoint::bind(
        &endpoint_path,
        worker_id,
        "trusted:bacnet-cov-e2e",
        PeerIdentity {
            pid: process_identity.pid,
            uid,
            gid,
        },
        generation,
        Duration::from_millis(150),
    )
    .unwrap();
    let dispatched = Arc::new(AtomicUsize::new(0));
    let stop_endpoint = Arc::new(AtomicBool::new(false));
    let thread_stop = stop_endpoint.clone();
    let thread_dispatched = dispatched.clone();
    let endpoint_client = service.client();
    let endpoint_thread = thread::spawn(move || {
        while !thread_stop.load(Ordering::Acquire) {
            match endpoint.receive_and_dispatch(
                &endpoint_client,
                &endpoint_identity,
                0,
                0,
                Duration::from_secs(3),
            ) {
                Ok((_, header, count)) => {
                    if header.kind == WorkerFrameKind::AppRequest2 && count == 1 {
                        let observed = thread_dispatched.fetch_add(1, Ordering::AcqRel) + 1;
                        if observed <= 4 {
                            eprintln!(
                                "Station accepted COV Worker RPC: kind={:?} count={count}",
                                header.kind
                            );
                        }
                    } else {
                        eprintln!(
                            "Station UDS received non-COV frame: kind={:?} count={count}",
                            header.kind
                        );
                    }
                }
                Err(avic_system_runtime::worker_uds::WorkerUdsError::AcceptTimeout) => {}
                Err(error) => {
                    eprintln!("COV Worker UDS dispatch error: {error:?}");
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    });

    let config = json!({
        "protocol": "bacnet-ip",
        "host": local_ip.to_string(),
        "port": 47808,
        "local_port": local_port,
        "network_number": 1,
        "device_instance": 1234,
        "timeout_ms": 1000,
        "data_plane": {
            "endpoint": endpoint_path.to_string_lossy(),
            "expected_server_pid": std::process::id(),
            "connect_timeout_ms": 1000,
            "io_timeout_ms": 2000,
            "worker_id": worker_id,
            "generation": generation,
            "runtime_generation": epoch,
            "epoch": epoch,
            "session_id": context.session_id,
            "expected_server_uid": uid,
            "expected_server_gid": gid
        },
        "point_bindings": [
            {
                "device_instance": 1234,
                "object_type": 2,
                "object_instance": 90,
                "property_id": 85,
                "point_id": "cov.e2e.present_value"
            },
            {
                "device_instance": 1234,
                "object_type": 1,
                "object_instance": 90,
                "property_id": 85,
                "point_id": "ahu.ao90"
            }
        ]
    });
    supervisor
        .inject_config_before_configure(worker_id, config)
        .unwrap();
    supervisor.resume_startup(worker_id).unwrap();
    let running_deadline = Instant::now() + Duration::from_secs(8);
    loop {
        supervisor.watchdog_tick();
        if supervisor.status(worker_id).unwrap().state == WorkerState::Running {
            break;
        }
        assert!(
            Instant::now() < running_deadline,
            "C Worker failed CONFIGURE/START: worker_status={:?}",
            supervisor.status(worker_id)
        );
        thread::sleep(Duration::from_millis(5));
    }

    let mut packet = [0u8; 2048];
    let (packet_len, _worker_addr) = match receiver.recv_from(&mut packet) {
        Ok(value) => value,
        Err(error) => panic!(
            "actual C Worker must send confirmed COV Notification over BACnet/IP UDP; dispatched_cov_rpcs={}; worker_status={:?}; receive_error={error:?}",
            dispatched.load(Ordering::Acquire),
            supervisor.status(worker_id)
        ),
    };
    assert!(packet_len >= 10);
    assert_eq!(
        &packet[0..2],
        &[0x81, 0x0a],
        "BACnet/IP BVLC Original-Unicast-NPDU"
    );
    assert_eq!(
        u16::from_be_bytes([packet[2], packet[3]]) as usize,
        packet_len
    );
    let apdu_offset = confirmed_apdu_offset(&packet, packet_len);
    assert_eq!(packet[apdu_offset] & 0xf0, 0x00, "Confirmed Request APDU");
    assert_ne!(
        packet[apdu_offset + 2],
        0,
        "Confirmed COV Notification must carry a nonzero Invoke-ID"
    );
    assert_eq!(
        packet[apdu_offset + 3],
        1,
        "Confirmed COV Notification service choice"
    );
    assert_eq!(
        dispatched.load(Ordering::Acquire),
        1,
        "Worker must have claimed exactly one Station COV lease before UDP send"
    );

    // The peer has received the confirmed COV datagram, but no SimpleACK
    // reaches the Worker and no Station settlement RPC can be sent.
    let first_pid = supervisor
        .status(worker_id)
        .unwrap()
        .pid
        .expect("running BACnet Worker must expose its process id");
    kill_worker_process(first_pid);
    let crash_deadline = Instant::now() + Duration::from_secs(8);
    loop {
        supervisor.watchdog_tick();
        let status = supervisor.status(worker_id).unwrap();
        if status.pid.is_none() {
            break;
        }
        assert!(
            Instant::now() < crash_deadline,
            "Supervisor must observe the killed BACnet Worker before lease recovery"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        dispatched.load(Ordering::Acquire),
        1,
        "crashed Worker must not report a post-ACK settlement to Station"
    );

    // watchdog_tick observed and reaped the killed process (pid=None).
    drop(supervisor);

    stop_endpoint.store(true, Ordering::Release);
    endpoint_thread.join().unwrap();
    avic_system_runtime::host_control::StationRuntimeControlClient::revoke_binding(
        &adapter,
        &context.session_id,
    )
    .unwrap();
    avic_system_runtime::host_control::StationRuntimeControlClient::confirm_process_reaped(
        &adapter,
        &context.session_id,
        process_identity,
    )
    .unwrap();
    service.shutdown().unwrap();

    let recovery_clock = StationMonotonicClock::new();
    let recovery_now = recovery_clock.now_ms();
    let mut recovered = StationRuntime::new(station_id, generation).unwrap();
    let recovered_count = recovered
        .attach_bacnet_cov_delivery_journal(&journal_path, recovery_now)
        .unwrap();
    assert_eq!(
        recovered_count, 1,
        "Station restart must recover the in-flight lease left by the crashed Worker"
    );
    recovered.start().unwrap();
    thread::sleep(Duration::from_millis(40));
    let retry = recovered
        .claim_next_bacnet_cov_delivery(&subscriber, recovery_clock.now_ms(), 50)
        .unwrap()
        .expect("unsettled COV delivery must be requeued after Station restart");
    assert_eq!(
        retry.attempt, 2,
        "recovery must increment the delivery attempt"
    );
    assert_eq!(retry.candidate.source_revision, 2);
    assert_eq!(retry.candidate.value, BacnetServerValue::Real(24.0));
    recovered
        .complete_bacnet_cov_delivery(retry.delivery_id, recovery_clock.now_ms())
        .unwrap();
    drop(recovered);

    let settled_clock = StationMonotonicClock::new();
    let settled_now = settled_clock.now_ms();
    let mut settled = StationRuntime::new(station_id, generation).unwrap();
    settled
        .attach_bacnet_cov_delivery_journal(&journal_path, settled_now)
        .unwrap();
    settled.start().unwrap();
    thread::sleep(Duration::from_millis(40));
    assert!(
        settled
            .claim_next_bacnet_cov_delivery(&subscriber, settled_clock.now_ms(), 50,)
            .unwrap()
            .is_none(),
        "recovered retry must remain settled after a second WAL reopen"
    );
    drop(settled);

    fs::set_permissions(&trusted_executable, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&workers, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_dir_all(&root).unwrap();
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
                "point.write",
                "point.poll_batch",
                "history.read",
                "schedule.discover",
                "schedule.details.read",
                "schedule.calendar.read",
                "diagnostics.read",
                "cov.client.subscription",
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
        if process_spawned && status.state == WorkerState::Ready && status.pid != Some(first_pid) {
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

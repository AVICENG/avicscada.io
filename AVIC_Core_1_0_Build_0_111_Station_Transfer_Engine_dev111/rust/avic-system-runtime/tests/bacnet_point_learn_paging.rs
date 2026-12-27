//! Real Rust Supervisor + BACnet C Worker + pinned BACnet/IP simulator test.
//! CI provisions 120 additional Analog Input objects with long Descriptions.
//! Learn must retry oversized pages at the same Object_List cursor, then finish
//! without gaps or duplicates under Host Control's 64 KiB response boundary.

use avic_system_runtime::command_channel::{
    BacnetWriteValue, CommandDispatchFrame, ProtocolWrite, TrustedCommandBinding,
    COMMAND_CHANNEL_MAJOR, COMMAND_CHANNEL_MINOR,
};
use avic_system_runtime::driver_instance::DriverInstanceDescriptor;
use avic_system_runtime::host_control::{
    HOST_CONTROL_CONTRACT, HOST_CONTROL_MUTATION_VERSION, MAX_HOST_CONTROL_RESPONSE_BYTES,
};
use avic_system_runtime::ipc::IpcEnvelope;
use avic_system_runtime::worker_registry::WorkerRegistry;
use avic_system_runtime::{WorkerState, WorkerSupervisor, MAX_IPC_FRAME_BYTES};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HOST_RESPONSE_LIMIT: usize = MAX_HOST_CONTROL_RESPONSE_BYTES;
const PAGE_SIZE: u64 = 40;
const DEVICE_INSTANCE: u64 = 123;

fn next_learn_page_size(current: u64) -> Option<u64> {
    match current {
        40 => Some(20),
        20 => Some(10),
        10 => Some(5),
        5 => Some(1),
        _ => None,
    }
}

fn expected_learn_value_property(object_type: u64) -> u64 {
    match object_type {
        8 => 112,
        9 => 36,
        10 => 42,
        15 => 17,
        16 => 92,
        18 => 125,
        20 | 25 | 27 => 141,
        29 => 208,
        _ => 85,
    }
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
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

fn wait_for_authenticated_running_worker(supervisor: &mut WorkerSupervisor, worker_id: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let events = supervisor.watchdog_tick();
        if let Some(fault) = events.iter().find(|event| {
            event.worker_id == worker_id
                && matches!(
                    event.action,
                    avic_system_runtime::WatchdogAction::Fault
                        | avic_system_runtime::WatchdogAction::RestartLimitReached
                )
        }) {
            panic!("Rust Supervisor startup failed: {:?}", fault.detail);
        }
        let status = supervisor
            .status(worker_id)
            .unwrap_or_else(|error| panic!("read Worker startup status failed: {error:?}"));
        match status.state {
            WorkerState::Running => return,
            WorkerState::Exited
            | WorkerState::Quarantined
            | WorkerState::RestartLimitReached
            | WorkerState::Stopped => {
                panic!("BACnet Worker did not reach authenticated RUNNING: {status:?}");
            }
            WorkerState::Starting | WorkerState::Ready | WorkerState::Backoff => {}
        }
        assert!(
            Instant::now() < deadline,
            "BACnet Worker did not complete INITIALIZE → CONFIGURE → START handshake; last status: {status:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn worker_command(
    supervisor: &mut WorkerSupervisor,
    worker_id: &str,
    kind: &str,
    payload: Value,
    sequence_timeout: Duration,
) -> (IpcEnvelope, usize) {
    let frame = supervisor
        .request_worker_command(worker_id, kind, payload, sequence_timeout)
        .unwrap_or_else(|error| panic!("Rust Supervisor {kind} command failed: {error:?}"));
    assert!(frame.len() <= MAX_IPC_FRAME_BYTES);
    let frame_size = frame.len();
    let envelope = IpcEnvelope::parse(&frame)
        .unwrap_or_else(|error| panic!("Rust Supervisor rejected {kind} IPC envelope: {error:?}"));
    (envelope, frame_size)
}

#[test]
#[ignore = "requires the pinned BACnet/IP simulator and real C Worker"]
fn rust_supervisor_collects_all_learn_pages_from_real_c_worker_and_simulator() {
    let (Some(worker_path), Some(simulator_path), Some(interface_name)) = (
        std::env::var_os("AVIC_BACNET_C_WORKER_PATH"),
        std::env::var_os("AVIC_BACNET_SIMULATOR_PATH"),
        std::env::var_os("AVIC_BACNET_INTERFACE"),
    ) else {
        panic!("BACnet Learn E2E requires BACnet C Worker, simulator and interface paths");
    };
    let worker_path = PathBuf::from(worker_path);
    let simulator_path = PathBuf::from(simulator_path);
    let interface_name = interface_name.to_string_lossy().into_owned();
    assert!(worker_path.is_absolute() && worker_path.is_file());
    assert!(simulator_path.is_absolute() && simulator_path.is_file());
    assert!(!interface_name.trim().is_empty());

    let mut simulator = ChildGuard(
        Command::new(&simulator_path)
            .arg(DEVICE_INSTANCE.to_string())
            .env("BACNET_IFACE", &interface_name)
            .env("BACNET_IP_PORT", "47808")
            .env("BACNET_IP_BROADCAST_PORT", "47808")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start pinned BACnet/IP simulator"),
    );
    thread::sleep(Duration::from_secs(1));
    assert!(
        simulator.0.try_wait().unwrap().is_none(),
        "BACnet simulator exited during startup"
    );

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let state_dir = std::env::temp_dir().join(format!("avic-bacnet-learn-pages-{nonce}"));
    let worker_root = state_dir.join("workers");
    fs::create_dir_all(&worker_root).expect("create protected test directory");
    permissions(&state_dir, 0o700);

    let worker_name = if cfg!(windows) {
        "avic-bacnet-c-worker.exe"
    } else {
        "avic-bacnet-c-worker"
    };
    let trusted_executable = worker_root.join(worker_name);
    fs::copy(&worker_path, &trusted_executable).expect("copy C Worker into trusted registry root");
    permissions(&trusted_executable, 0o500);
    permissions(&worker_root, 0o500);
    let executable_sha256 = format!(
        "{:x}",
        Sha256::digest(fs::read(&trusted_executable).expect("read trusted C Worker"))
    );

    let local_port = UdpSocket::bind(("127.0.0.1", 0))
        .expect("reserve ephemeral BACnet/IP client port")
        .local_addr()
        .expect("read ephemeral BACnet/IP client port")
        .port();

    let registry_document = json!({
        "contract": "avic.runtime.worker-registry",
        "version": 2,
        "worker_root": "workers",
        "workers": [{
            "id": "bacnet-ip-template",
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
                "network_number": 1,
                "device_instance": 4194303,
                "timeout_ms": 10000
            },
            "scope": {
                "installation_id": "template-install",
                "project_id": "template-project",
                "station_id": "template-station",
                "driver_instance_id": "template-driver",
                "worker_id": "a1111111-b222-4333-8444-555555555555"
            },
            "identity": {
                "driver_id": "bacnet-ip",
                "package_version": "0.1.0",
                "package_sha256": "a".repeat(64),
                "ipc_contract_version": "1.0",
                "capabilities": [
                    "point.read",
                    "point.write",
                    "point.poll_batch",
                    "history.read",
                    "schedule.discover",
                    "schedule.details.read",
                    "schedule.calendar.read",
                    "diagnostics.read",
                    "cov.client.subscription"
                ]
            },
            "restart": {
                "max_restarts": 0,
                "initial_backoff_ms": 100,
                "maximum_backoff_ms": 500
            }
        }],
        "profiles": [{
            "profile_id": "bacnet-ip-v1",
            "template_worker_id": "bacnet-ip-template",
            "driver_id": "bacnet-ip",
            "config_schema_version": 1,
            "config_schema": {
                "protocol": "string",
                "host": "string",
                "port": "unsigned_integer",
                "local_port": "unsigned_integer",
                "network_number": "unsigned_integer",
                "device_instance": "unsigned_integer",
                "timeout_ms": "unsigned_integer"
            }
        }]
    });
    let registry_bytes = serde_json::to_vec(&registry_document).unwrap();
    let registry_path = state_dir.join("worker-registry.json");
    fs::write(&registry_path, &registry_bytes).expect("write pinned Worker registry");
    permissions(&registry_path, 0o600);
    let registry_sha256 = format!("{:x}", Sha256::digest(&registry_bytes));
    let registry = WorkerRegistry::load(&registry_path, &registry_sha256)
        .expect("load digest-pinned BACnet/IP Worker profile");

    let descriptor_value = json!({
        "profile_id": "bacnet-ip-v1",
        "installation_id": "install-bacnet-learn-pages",
        "project_id": "project-bacnet-learn-pages",
        "station_id": "station-bacnet-learn-pages",
        "driver_instance_id": "driver-bacnet-learn-pages",
        "generation": 1,
        "config_schema_version": 1,
        "config": {
            "protocol": "bacnet-ip",
            "host": "127.0.0.1",
            "port": 47808,
            "local_port": local_port,
            "network_number": 1,
            "device_instance": 4194303,
            "timeout_ms": 10000
        }
    });
    let descriptor = DriverInstanceDescriptor::parse(&descriptor_value)
        .expect("parse trusted BACnet driver descriptor");
    let prepared = registry
        .prepare_instance(&descriptor)
        .expect("prepare BACnet C Worker from trusted profile");
    let worker_id = prepared.spec.id.clone();

    let mut supervisor = WorkerSupervisor::new();
    supervisor
        .start(prepared.spec)
        .expect("Rust Supervisor must initialize the real C Worker");
    // WorkerSupervisor::start queues INITIALIZE; the Host watchdog owns the
    // authenticated READY → CONFIGURE → START transitions. Do not send protocol
    // commands until the full handshake has been admitted and the Worker is RUNNING.
    wait_for_authenticated_running_worker(&mut supervisor, &worker_id);

    let (discovery, _) = worker_command(
        &mut supervisor,
        &worker_id,
        "discover",
        json!({
            "low_device_instance": DEVICE_INSTANCE,
            "high_device_instance": DEVICE_INSTANCE,
            "timeout_ms": 5000,
            "max_devices": 16
        }),
        Duration::from_secs(12),
    );
    assert_eq!(discovery.kind, "discover_result");
    let device = discovery
        .payload
        .get("devices")
        .and_then(Value::as_array)
        .and_then(|devices| {
            devices.iter().find(|item| {
                item.get("device_instance").and_then(Value::as_u64) == Some(DEVICE_INSTANCE)
            })
        })
        .expect("Rust-hosted C Worker must discover the BACnet simulator");

    let minimum_objects = std::env::var("AVIC_BACNET_MIN_OBJECTS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(100);
    assert!(
        minimum_objects >= 100,
        "paging fixture must exercise at least 100 objects"
    );
    let expected_count = device
        .get("properties")
        .and_then(|properties| properties.get("object_list_count"))
        .and_then(|count| count.get("value"))
        .and_then(Value::as_u64)
        .filter(|count| *count >= minimum_objects && *count <= 4096)
        .expect("test simulator did not expose the configured BACnet object count");

    let expect_long_description = matches!(
        std::env::var("AVIC_BACNET_EXPECT_LONG_DESCRIPTION").as_deref(),
        Ok("1")
    );
    let mut offset = 0u64;
    let mut page_size = PAGE_SIZE;
    let mut oversized_retries = 0usize;
    let mut pages = 0usize;
    let mut objects = Vec::new();
    let mut names = Vec::new();
    let mut properties = Vec::new();
    let mut max_host_response = 0usize;

    loop {
        let (page, worker_frame_size) = worker_command(
            &mut supervisor,
            &worker_id,
            "enumerate_point_objects",
            json!({
                "device_instance": DEVICE_INSTANCE,
                "timeout_ms": 10000,
                "offset": offset,
                "limit": page_size
            }),
            Duration::from_secs(17),
        );
        assert_eq!(page.kind, "point_object_enumeration_result");
        let page_payload = page.payload;
        let host_response = json!({
            "contract": HOST_CONTROL_CONTRACT,
            "version": HOST_CONTROL_MUTATION_VERSION,
            "request_id": "11111111-2222-4333-8444-555555555555",
            "ok": true,
            "result": {
                "worker_id": worker_id.clone(),
                "runtime_generation": 1,
                "result": page_payload.clone()
            }
        });
        let host_response_size = serde_json::to_vec(&host_response).unwrap().len();
        if host_response_size > HOST_RESPONSE_LIMIT {
            page_size = next_learn_page_size(page_size).unwrap_or_else(|| {
                panic!(
                    "single-object Learn response still exceeds 64 KiB at offset {offset}: {host_response_size} bytes (worker frame {worker_frame_size})"
                )
            });
            oversized_retries += 1;
            continue;
        }
        let page_objects = page_payload["objects"].as_array().expect("page objects");
        let page_names = page_payload["object_names"].as_array().expect("page names");
        let page_properties = page_payload["object_properties"]
            .as_array()
            .expect("page properties");
        let page_count = page_payload["page_count"].as_u64().expect("page count");
        let next_offset = page_payload["next_offset"].as_u64().expect("next offset");
        let has_more = page_payload["has_more"].as_bool().expect("has_more");

        assert_eq!(page_payload["complete"], true);
        assert_eq!(page_payload["device_instance"], DEVICE_INSTANCE);
        assert_eq!(page_payload["object_count"], expected_count);
        assert_eq!(page_payload["offset"], offset);
        assert_eq!(page_count, page_objects.len() as u64);
        assert!(!page_objects.is_empty() && page_objects.len() <= page_size as usize);
        assert!(page_names.len() <= page_size as usize);
        assert!(page_properties.len() <= (page_size * 2) as usize);
        assert_eq!(next_offset, offset + page_count);
        assert_eq!(has_more, next_offset < expected_count);
        for (index, object) in page_objects.iter().enumerate() {
            assert_eq!(
                object["array_index"].as_u64(),
                Some(offset + index as u64 + 1),
                "Object_List page must be contiguous and ordered"
            );
            let object_type = object["object_type"].as_u64().expect("object type");
            let object_instance = object["object_instance"].as_u64().expect("object instance");
            let name = &page_names[index];
            assert_eq!(
                name["property_id"], 77,
                "each candidate must carry Object_Name"
            );
            assert_eq!(name["object"]["object_type"].as_u64(), Some(object_type));
            assert_eq!(
                name["object"]["object_instance"].as_u64(),
                Some(object_instance)
            );
            assert!(matches!(
                name["status"].as_str(),
                Some("success" | "read_error")
            ));

            let value_property = &page_properties[index * 2];
            let description_property = &page_properties[index * 2 + 1];
            for property in [value_property, description_property] {
                assert_eq!(
                    property["object"]["object_type"].as_u64(),
                    Some(object_type)
                );
                assert_eq!(
                    property["object"]["object_instance"].as_u64(),
                    Some(object_instance)
                );
                assert!(
                    matches!(property["status"].as_str(), Some("success" | "read_error")),
                    "Learn must preserve a recognized per-property result, got: {property}"
                );
            }
            assert_eq!(
                value_property["property_id"].as_u64(),
                Some(expected_learn_value_property(object_type)),
                "Learn must request the Niagara type-specific primary value property"
            );
            assert_eq!(
                description_property["property_id"].as_u64(),
                Some(28),
                "Learn must request Description after the primary value"
            );
            if expect_long_description
                && object_type == 0
                && (1000..1120).contains(&object_instance)
            {
                let expected_description = "D".repeat(1200);
                assert!(
                    description_property
                        .to_string()
                        .contains(expected_description.as_str()),
                    "long Description fixture was truncated or not returned for object {object_instance}"
                );
            }
        }

        max_host_response = max_host_response.max(host_response_size);

        objects.extend(page_objects.iter().cloned());
        names.extend(page_names.iter().cloned());
        properties.extend(page_properties.iter().cloned());
        pages += 1;
        offset = next_offset;
        if !has_more {
            break;
        }
        assert!(pages <= 102, "Learn page count exceeded 4096-object bound");
    }

    assert!(
        pages >= 3,
        "100+ object test must cross at least three pages"
    );
    if expect_long_description {
        assert!(
            oversized_retries > 0,
            "long Description fixture did not force a 64 KiB page retry"
        );
    }
    assert_eq!(objects.len() as u64, expected_count);
    assert_eq!(names.len() as u64, expected_count);
    let unique_objects: HashSet<(u64, u64)> = objects
        .iter()
        .map(|object| {
            (
                object["object_type"].as_u64().expect("object type"),
                object["object_instance"].as_u64().expect("object instance"),
            )
        })
        .collect();
    assert_eq!(
        unique_objects.len() as u64,
        expected_count,
        "Learn must not duplicate BACnet object identities across pages"
    );
    assert_eq!(
        properties.len() as u64,
        expected_count * 2,
        "every learned object must have both Niagara discovery properties"
    );
    assert_eq!(
        objects
            .first()
            .and_then(|object| object["array_index"].as_u64()),
        Some(1)
    );
    assert_eq!(
        objects
            .last()
            .and_then(|object| object["array_index"].as_u64()),
        Some(expected_count)
    );

    // Exercise the typed, lease-bound WriteProperty lane through Rust
    // Supervisor, the C Worker and the remote BACnet/IP simulator. The caller
    // supplies a reserved sequence; production Host Control obtains it from
    // Station's durable command ledger before invoking this Supervisor lane.
    let write_binding = TrustedCommandBinding {
        worker_id: worker_id.clone(),
        driver_instance_id: "driver-bacnet-learn-pages".to_owned(),
        station_id: "station-bacnet-learn-pages".to_owned(),
        artifact_id: "artifact-bacnet-learn-pages".to_owned(),
        lease_id: "lease-bacnet-learn-pages".to_owned(),
        generation: 1,
        fencing_epoch: 1,
    };
    let write_frame = CommandDispatchFrame {
        protocol_major: COMMAND_CHANNEL_MAJOR,
        protocol_minor: COMMAND_CHANNEL_MINOR,
        command_id: "11111111-2222-4333-8444-555555555555".to_owned(),
        correlation_id: "11111111-2222-4333-8444-555555555555".to_owned(),
        worker_id: worker_id.clone(),
        driver_instance_id: "driver-bacnet-learn-pages".to_owned(),
        station_id: "station-bacnet-learn-pages".to_owned(),
        artifact_id: "artifact-bacnet-learn-pages".to_owned(),
        lease_id: "lease-bacnet-learn-pages".to_owned(),
        point_id: "plant.ao-1000".to_owned(),
        generation: 1,
        fencing_epoch: 1,
        deadline_monotonic_ns: 15_000_000_000,
        operation: ProtocolWrite::BacnetWriteProperty {
            device_instance: DEVICE_INSTANCE as u32,
            object_type: 1,
            object_instance: 1000,
            property_id: 85,
            array_index: None,
            priority: 16,
            value: BacnetWriteValue::Real(27.5),
        },
    };
    let write_payload = json!({
        "command_id": "11111111-2222-4333-8444-555555555555",
        "reservation_sequence": 1,
        "device_instance": DEVICE_INSTANCE,
        "object_type": 1,
        "object_instance": 1000,
        "property_id": 85,
        "array_index": u32::MAX,
        "priority": 16,
        "value": { "kind": "real", "value": 27.5 },
        "timeout_ms": 10000
    });
    let write_frame_bytes = supervisor
        .request_authorized_bacnet_write(
            &worker_id,
            &write_frame,
            &write_binding,
            1,
            1,
            write_payload,
            Duration::from_secs(12),
        )
        .expect("Station-reserved BACnet WriteProperty must reach the C Worker");
    let write = IpcEnvelope::parse(&write_frame_bytes)
        .expect("parse supervised BACnet WriteProperty response");
    assert_eq!(write.kind, "write_result");
    assert_eq!(
        write.payload.get("command_id").and_then(Value::as_str),
        Some("11111111-2222-4333-8444-555555555555")
    );
    assert_eq!(
        write
            .payload
            .get("reservation_sequence")
            .and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        write.payload.get("acknowledged").and_then(Value::as_bool),
        Some(true)
    );
    let write_readback = write
        .payload
        .get("readback")
        .expect("remote Present_Value readback after WriteProperty ACK");
    assert_eq!(
        write_readback.get("value_type").and_then(Value::as_str),
        Some("real")
    );
    let readback_value = write_readback
        .get("value")
        .and_then(Value::as_f64)
        .expect("typed remote analog readback");
    assert!(
        (readback_value - 27.5).abs() < 0.001,
        "remote controller readback mismatch: {readback_value}"
    );
    let commanded_slot = write
        .payload
        .get("priority_slot")
        .expect("independent Priority_Array slot readback after write");
    assert_eq!(
        commanded_slot.get("value_type").and_then(Value::as_str),
        Some("real")
    );
    assert_eq!(
        commanded_slot.get("value").and_then(Value::as_f64),
        Some(27.5)
    );

    // Release the same AO priority slot with BACnet NULL. This must be a
    // second sequence-fenced command, and the C Worker must independently
    // read Priority_Array[16] back as NULL before reporting success.
    let relinquish_command_id = "22222222-3333-4444-8555-666666666666";
    let relinquish_frame = CommandDispatchFrame {
        protocol_major: COMMAND_CHANNEL_MAJOR,
        protocol_minor: COMMAND_CHANNEL_MINOR,
        command_id: relinquish_command_id.to_owned(),
        correlation_id: relinquish_command_id.to_owned(),
        worker_id: worker_id.clone(),
        driver_instance_id: "driver-bacnet-learn-pages".to_owned(),
        station_id: "station-bacnet-learn-pages".to_owned(),
        artifact_id: "artifact-bacnet-learn-pages".to_owned(),
        lease_id: "lease-bacnet-learn-pages".to_owned(),
        point_id: "plant.ao-1000".to_owned(),
        generation: 1,
        fencing_epoch: 1,
        deadline_monotonic_ns: 15_000_000_000,
        operation: ProtocolWrite::BacnetWriteProperty {
            device_instance: DEVICE_INSTANCE as u32,
            object_type: 1,
            object_instance: 1000,
            property_id: 85,
            array_index: None,
            priority: 16,
            value: BacnetWriteValue::Null,
        },
    };
    let relinquish_payload = json!({
        "command_id": relinquish_command_id,
        "reservation_sequence": 2,
        "device_instance": DEVICE_INSTANCE,
        "object_type": 1,
        "object_instance": 1000,
        "property_id": 85,
        "array_index": u32::MAX,
        "priority": 16,
        "value": { "kind": "null", "value": null },
        "timeout_ms": 10000
    });
    let relinquish_frame_bytes = supervisor
        .request_authorized_bacnet_write(
            &worker_id,
            &relinquish_frame,
            &write_binding,
            2,
            1,
            relinquish_payload,
            Duration::from_secs(12),
        )
        .expect("sequence-fenced BACnet NULL relinquish must reach the C Worker");
    let relinquish = IpcEnvelope::parse(&relinquish_frame_bytes)
        .expect("parse supervised BACnet relinquish response");
    assert_eq!(relinquish.kind, "write_result");
    assert_eq!(
        relinquish.payload.get("command_id").and_then(Value::as_str),
        Some(relinquish_command_id)
    );
    assert_eq!(
        relinquish
            .payload
            .get("reservation_sequence")
            .and_then(Value::as_u64),
        Some(2)
    );
    assert_eq!(
        relinquish
            .payload
            .get("acknowledged")
            .and_then(Value::as_bool),
        Some(true)
    );
    let relinquished_slot = relinquish
        .payload
        .get("priority_slot")
        .expect("independent Priority_Array[16] readback after relinquish");
    assert_eq!(
        relinquished_slot.get("value_type").and_then(Value::as_str),
        Some("null")
    );
    assert!(
        relinquished_slot.get("value").is_some_and(Value::is_null),
        "BACnet NULL must clear the exact commanded priority slot"
    );
    let relinquished_present_value = relinquish
        .payload
        .get("readback")
        .expect("independent Present_Value readback after relinquish");
    assert_eq!(
        relinquished_present_value
            .get("value_type")
            .and_then(Value::as_str),
        Some("real")
    );
    assert!(
        relinquished_present_value
            .get("value")
            .and_then(Value::as_f64)
            .is_some(),
        "Present_Value must remain independently readable after relinquish"
    );

    let unpaged_response = json!({
        "contract": HOST_CONTROL_CONTRACT,
        "version": HOST_CONTROL_MUTATION_VERSION,
        "request_id": "11111111-2222-4333-8444-555555555555",
        "ok": true,
        "result": {
            "worker_id": worker_id.clone(),
            "runtime_generation": 1,
            "result": {
                "stage": "object_list",
                "complete": true,
                "device_instance": DEVICE_INSTANCE,
                "object_count": expected_count,
                "objects": objects.clone(),
                "object_names": names.clone(),
                "object_properties": properties.clone()
            }
        }
    });
    let unpaged_host_response_size = serde_json::to_vec(&unpaged_response).unwrap().len();
    assert!(
        unpaged_host_response_size > HOST_RESPONSE_LIMIT,
        "test fixture must reproduce the original single-response overflow: {unpaged_host_response_size} bytes"
    );

    supervisor.stop(&worker_id).expect("stop C Worker cleanly");
    drop(supervisor);
    drop(registry);
    permissions(&trusted_executable, 0o700);
    permissions(&worker_root, 0o700);
    permissions(&state_dir, 0o700);
    fs::remove_dir_all(&state_dir).expect("remove protected test fixture");
    drop(simulator);
    eprintln!(
        "BACnet adaptive byte-aware Learn through Rust Supervisor + C Worker + simulator: PASS ({expected_count} objects, {pages} pages, {oversized_retries} same-cursor oversized retries, effective page limit {page_size}, max page {max_host_response} bytes, unpaged response {unpaged_host_response_size} bytes)"
    );
}

from __future__ import annotations

import os
import socketserver
import threading
import subprocess
from datetime import datetime, timezone
from uuid import uuid4

from avic_core.application import CoreApplication
from avic_core.domain.models import Platform, Project, Station
from avic_core.drivers import manager as manager_module
from avic_core.drivers.manager import DriverInstance


def _test_runtime_data_plane(worker, point_bindings):
    descriptor = {
        "expected_server_pid": os.getpid(),
        "connect_timeout_ms": 100,
        "io_timeout_ms": 100,
        "worker_id": worker.worker_id,
        "generation": worker.generation,
        "runtime_generation": 1,
        "epoch": 1,
        "session_id": f"test-session-{worker.worker_id}",
    }
    if os.name == "nt":
        descriptor.update({
            "endpoint": rf"\\.\pipe\avic-test-unused-{worker.worker_id}",
            "expected_server_sid": "S-1-5-18",
        })
    else:
        descriptor.update({
            "endpoint": f"/tmp/avic-test-unused-{worker.worker_id}.sock",
            "expected_server_uid": os.geteuid(),
            "expected_server_gid": os.getegid(),
        })
    return {"data_plane": descriptor, "point_bindings": point_bindings}



def test_driver_manager_selects_c_libmodbus_worker_for_modbus(tmp_path, monkeypatch):
    executable = tmp_path / ("avic-modbus-c-worker.exe" if os.name == "nt" else "avic-modbus-c-worker")
    executable.write_bytes(b"test placeholder")
    if os.name != "nt":
        executable.chmod(0o755)

    captured = {}

    class FakeCAdapter:
        def __init__(self, **kwargs):
            captured.update(kwargs)

    monkeypatch.setattr(manager_module, "NativeWorkerPointAdapter", FakeCAdapter)
    # The manager no longer imports or exposes an in-process Python Modbus client.
    assert not hasattr(manager_module, "ModbusTcpClient")

    with CoreApplication(tmp_path / "data", c_worker_command=executable) as core:
        platform = Platform(name="AVIC Platform")
        project = Project(name="C Worker Project", platform_id=platform.id)
        station = Station(name="C Worker Station", project_id=project.id)
        core.repository.save(platform)
        core.repository.save(project)
        core.repository.save(station)

        instance = DriverInstance(
            name="Modbus C", station_id=station.id,
            driver_id="modbus-tcp", protocol="Modbus TCP",
            config={
                "engine": "c", "host": "192.0.2.10", "port": 502,
                "unit_id": 1, "timeout": 2.0,
                "bindings": [{
                    "point_id": "point-1", "function": 3,
                    "address": 0, "count": 1, "data_type": "uint16",
                }],
            },
        )
        core.repository.save(instance)

        adapter = core.driver_manager._build_modbus_adapter(core, instance)
        assert isinstance(adapter, FakeCAdapter)
        assert captured["worker_command"] == [str(executable.resolve())]
        assert captured["protocol"] == "modbus-tcp"
        assert captured["worker_mode"] == "C_LIBMODBUS_READ_ONLY"
        assert captured["bindings"][0]["point_id"] == "point-1"
        assert captured["generation"] == 1

        catalog = {item["driver_id"]: item for item in core.driver_manager.catalog()}
        assert "c" in catalog["modbus-tcp"]["supported_engines"]
        assert catalog["modbus-tcp"]["c_engine_available"] is True
        # A registered TCP executable must never advertise RTU executable availability.
        assert catalog["modbus-rtu"]["c_engine_available"] is False


def test_c_worker_registration_requires_absolute_existing_executable(tmp_path):
    with CoreApplication(tmp_path / "data") as core:
        import pytest
        with pytest.raises(ValueError, match="absolute"):
            core.driver_manager.register_c_worker_command("avic-modbus-c-worker")


def test_compiled_c_worker_ipc_handshake_when_enabled():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    worker = NativeDriverWorker(
        [str(__import__("pathlib").Path(worker_path).resolve())],
        installation_id="install-c-test", project_id="project-c-test",
        station_id="station-c-test", driver_instance_id="driver-c-test",
        generation=1, timeout_seconds=3.0,
    )
    worker.start({
        "protocol": "modbus-tcp", "host": "127.0.0.1",
        "port": 502, "unit_id": 1, "timeout": 2.0,
    })
    try:
        assert worker.diagnostics()["started"] is True
        assert worker.diagnostics()["process_alive"] is True
    finally:
        worker.close()
    assert worker.diagnostics()["process_alive"] is False




def test_compiled_c_worker_negotiates_supervisor_ready_without_breaking_legacy_initialize():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    from pathlib import Path
    from avic_core.drivers.ipc import DriverEnvelope, encode_frame, read_frame

    process = subprocess.Popen(
        [str(Path(worker_path).resolve())],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        bufsize=0,
    )
    scope = {
        "installation_id": "install-ready-test",
        "project_id": "project-ready-test",
        "station_id": "station-ready-test",
        "driver_instance_id": "driver-ready-test",
        "worker_id": str(uuid4()), "generation": 1,
    }

    def exchange(kind, sequence, payload):
        envelope = DriverEnvelope(
            contract="avic.driver.ipc", version=1, message_id=str(uuid4()),
            kind=kind, **scope, sequence=sequence,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=None, payload=payload,
        )
        process.stdin.write(encode_frame(envelope))
        process.stdin.flush()
        response = read_frame(process.stdout)
        assert response is not None, f"Worker closed IPC during {kind}"
        return response

    try:
        ready = exchange("initialize", 1, {"handshake_version": 1, "driver_id": "modbus-tcp"})
        assert ready.kind == "ready"
        assert ready.payload == {
            # READY reports the negotiated catalog ID, not a generic protocol alias.
            "driver_id": "modbus-tcp",
            "package_version": "0.1.0",
            "ipc_contract_version": "1.0",
            "capabilities": ["point.read", "diagnostics.read"],
        }
        heartbeat_id = str(uuid4())
        heartbeat = DriverEnvelope(
            contract="avic.driver.ipc", version=1, message_id=heartbeat_id,
            kind="heartbeat", **scope, sequence=2,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=None, payload={"heartbeat_version": 1, "nonce": "modbus-heartbeat-1"},
        )
        process.stdin.write(encode_frame(heartbeat))
        process.stdin.flush()
        heartbeat_ack = read_frame(process.stdout)
        assert heartbeat_ack is not None and heartbeat_ack.kind == "heartbeat_ack"
        assert heartbeat_ack.correlation_id == heartbeat_id
        assert heartbeat_ack.payload == {
            "heartbeat_version": 1, "nonce": "modbus-heartbeat-1",
        }

        invalid_heartbeat = exchange(
            "heartbeat", 3, {"heartbeat_version": 1, "nonce": "not a valid nonce"},
        )
        assert invalid_heartbeat.kind == "error"
        assert invalid_heartbeat.payload["code"] == "INVALID_HEARTBEAT"

        invalid_stop = exchange("stop", 4, {"stop_version": 1})
        assert invalid_stop.kind == "error"
        assert invalid_stop.payload["code"] == "INVALID_STOP"

        stop_id = str(uuid4())
        stop_request = DriverEnvelope(
            contract="avic.driver.ipc", version=1, message_id=stop_id,
            kind="stop", **scope, sequence=5,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=None,
            payload={
                "stop_version": 1,
                "lifecycle_attempt_id": "33333333-3333-4333-8333-333333333333",
            },
        )
        process.stdin.write(encode_frame(stop_request))
        process.stdin.flush()
        stopped = read_frame(process.stdout)
        assert stopped is not None
        assert stopped.kind == "stop_ack"
        assert stopped.correlation_id == stop_id
        assert stopped.payload == {
            "stop_version": 1,
            "lifecycle_attempt_id": "33333333-3333-4333-8333-333333333333",
        }
        # STOP ACK is terminal: a queued post-STOP command must never be serviced.
        post_stop = DriverEnvelope(
            contract="avic.driver.ipc", version=1, message_id=str(uuid4()),
            kind="get_status", **scope, sequence=6,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=None, payload={},
        )
        process.stdin.write(encode_frame(post_stop))
        process.stdin.flush()
        process.stdin.close()
        assert read_frame(process.stdout) is None
        assert process.wait(timeout=3) == 3
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=3)


def test_compiled_c_worker_requires_runtime_admission_for_modbus_tcp_register_range():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    def recv_exact(sock, size):
        data = bytearray()
        while len(data) < size:
            chunk = sock.recv(size - len(data))
            if not chunk:
                raise ConnectionError("client closed Modbus test socket")
            data.extend(chunk)
        return bytes(data)

    class ModbusSimulatorHandler(socketserver.BaseRequestHandler):
        def handle(self):
            while True:
                try:
                    header = recv_exact(self.request, 7)
                    transaction_id = header[:2]
                    protocol_id = header[2:4]
                    length = int.from_bytes(header[4:6], "big")
                    unit_id = header[6]
                    if protocol_id != b"\x00\x00" or not 2 <= length <= 254:
                        return
                    pdu = recv_exact(self.request, length - 1)
                    if len(pdu) != 5 or pdu[0] != 3:
                        return
                    address = int.from_bytes(pdu[1:3], "big")
                    count = int.from_bytes(pdu[3:5], "big")
                    if not 1 <= count <= 125 or address + count > 65536:
                        return
                    data = b"".join(
                        (address + offset).to_bytes(2, "big")
                        for offset in range(count)
                    )
                    response_pdu = bytes((3, len(data))) + data
                    response = (
                        transaction_id + b"\x00\x00"
                        + (len(response_pdu) + 1).to_bytes(2, "big")
                        + bytes((unit_id,)) + response_pdu
                    )
                    self.request.sendall(response)
                except (OSError, ConnectionError):
                    return

    class ModbusSimulator(socketserver.ThreadingTCPServer):
        allow_reuse_address = True
        daemon_threads = True
        request_queue_size = 16

    with ModbusSimulator(("127.0.0.1", 0), ModbusSimulatorHandler) as server:
        server_thread = threading.Thread(target=server.serve_forever, daemon=True)
        server_thread.start()
        host, port = server.server_address
        import pytest
        from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

        worker = NativeDriverWorker(
            [str(__import__("pathlib").Path(worker_path).resolve())],
            installation_id="install-c-modbus-test", project_id="project-c-modbus-test",
            station_id="station-c-modbus-test", driver_instance_id="driver-c-modbus-test",
            generation=1, timeout_seconds=5.0,
        )
        try:
            worker.start({
                "protocol": "modbus-tcp", "host": host,
                "port": port, "unit_id": 7, "timeout": 2.0,
            })
            # The simulator returns a valid Modbus response. With no authenticated
            # Runtime endpoint/manifest, the Worker must withhold the values.
            with pytest.raises(NativeWorkerError, match="Runtime rejected or did not admit"):
                worker.read({
                    "protocol": "modbus-tcp", "host": host, "port": port,
                    "unit_id": 7, "timeout_ms": 2000,
                    "function": 3, "address": 7, "count": 3,
                })
        finally:
            worker.close()
            server.shutdown()
            server_thread.join(timeout=2)



def test_compiled_c_worker_fails_closed_on_replayed_ipc_sequence():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    from avic_core.drivers.ipc import DriverEnvelope, encode_frame, read_frame

    process = subprocess.Popen(
        [str(__import__("pathlib").Path(worker_path).resolve())],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        bufsize=0,
    )
    worker_id = str(uuid4())
    scope = {
        "installation_id": "install-sequence-test",
        "project_id": "project-sequence-test",
        "station_id": "station-sequence-test",
        "driver_instance_id": "driver-sequence-test",
        "worker_id": worker_id,
        "generation": 1,
    }

    def send(kind, sequence, payload):
        envelope = DriverEnvelope(
            contract="avic.driver.ipc", version=1, message_id=str(uuid4()),
            kind=kind, **scope, sequence=sequence,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=None, payload=payload,
        )
        process.stdin.write(encode_frame(envelope))
        process.stdin.flush()
        response = read_frame(process.stdout)
        if response is None:
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=2)
            stderr = process.stderr.read().decode("utf-8", errors="replace") if process.stderr else ""
            raise AssertionError(
                f"C Worker closed stdout during {kind}; exit_code={process.returncode}; stderr={stderr!r}"
            )
        return response

    try:
        assert send("initialize", 1, {}).kind == "initialized"
        assert send("configure", 2, {
            "protocol": "modbus-tcp", "host": "127.0.0.1",
            "port": 502, "unit_id": 1, "timeout": 2.0,
        }).kind == "configured"
        assert send("start", 3, {}).kind == "status"
        write_response = send("write", 4, {
            "protocol": "modbus-tcp", "address": 7, "value": 99,
        })
        assert write_response.kind == "error"
        assert write_response.payload["code"] == "WRITE_DISABLED"

        # A replayed sequence must terminate the worker before any new action.
        process.stdin.write(encode_frame(DriverEnvelope(
            contract="avic.driver.ipc", version=1, message_id=str(uuid4()),
            kind="get_status", **scope, sequence=4,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=None, payload={},
        )))
        process.stdin.flush()
        assert read_frame(process.stdout) is None
        assert process.wait(timeout=3) == 3
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=3)
        for stream in (process.stdin, process.stdout, process.stderr):
            if stream is not None:
                stream.close()


def test_compiled_c_worker_requires_runtime_admission_for_all_read_only_functions():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    def recv_exact(sock, size):
        data = bytearray()
        while len(data) < size:
            chunk = sock.recv(size - len(data))
            if not chunk:
                raise ConnectionError("client closed Modbus test socket")
            data.extend(chunk)
        return bytes(data)

    class ModbusReadFunctionSimulator(socketserver.BaseRequestHandler):
        def handle(self):
            while True:
                try:
                    header = recv_exact(self.request, 7)
                    tid, protocol_id = header[:2], header[2:4]
                    length, unit_id = int.from_bytes(header[4:6], "big"), header[6]
                    if protocol_id != b"\x00\x00" or not 2 <= length <= 254:
                        return
                    pdu = recv_exact(self.request, length - 1)
                    if len(pdu) != 5:
                        return
                    function = pdu[0]
                    address = int.from_bytes(pdu[1:3], "big")
                    count = int.from_bytes(pdu[3:5], "big")
                    if function == 1 and (count < 1 or count > 2000):
                        return
                    if function == 2 and (count < 1 or count > 2000):
                        return
                    if function in (3, 4) and (count < 1 or count > 125):
                        return
                    if function not in (1, 2, 3, 4) or address + count > 65536:
                        return
                    if function == 1:
                        data = bytes((0x55, 0x01))[:(count + 7) // 8]
                    elif function == 2:
                        data = bytes((0x02,))[:(count + 7) // 8]
                    elif function == 3:
                        data = b"".join((address + i).to_bytes(2, "big") for i in range(count))
                    else:
                        values = (0x1234, 0xABCD, 0x0102)
                        data = b"".join(values[i].to_bytes(2, "big") for i in range(count))
                    response_pdu = bytes((function, len(data))) + data
                    response = (tid + b"\x00\x00"
                        + (len(response_pdu) + 1).to_bytes(2, "big")
                        + bytes((unit_id,)) + response_pdu)
                    self.request.sendall(response)
                except (OSError, ConnectionError, IndexError):
                    return

    class ModbusSimulator(socketserver.ThreadingTCPServer):
        allow_reuse_address = True
        daemon_threads = True
        request_queue_size = 16

    cases = [
        (1, 9, [True, False, True, False, True, False, True, False, True]),
        (2, 3, [False, True, False]),
        (4, 2, [0x1234, 0xABCD]),
    ]
    with ModbusSimulator(("127.0.0.1", 0), ModbusReadFunctionSimulator) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        host, port = server.server_address
        import pytest
        from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError
        worker = NativeDriverWorker(
            [str(__import__("pathlib").Path(worker_path).resolve())],
            installation_id="install-c-modbus-functions", project_id="project-c-modbus-functions",
            station_id="station-c-modbus-functions", driver_instance_id="driver-c-modbus-functions",
            generation=1, timeout_seconds=5.0,
        )
        try:
            worker.start({
                "protocol": "modbus-tcp", "host": host,
                "port": port, "unit_id": 7, "timeout": 2.0,
            })
            for function, count, expected in cases:
                # Simulator replies are valid; no unadmitted value may escape.
                with pytest.raises(NativeWorkerError, match="Runtime rejected or did not admit"):
                    worker.read({
                        "protocol": "modbus-tcp", "host": host, "port": port,
                        "unit_id": 7, "timeout_ms": 2000,
                        "function": function, "address": 0, "count": count,
                    })
        finally:
            worker.close()
            server.shutdown()
            thread.join(timeout=2)


def test_windows_c_worker_com_port_normalizer_when_enabled():
    import pytest
    if os.name != "nt":
        pytest.skip("Windows COM namespace normalization is Windows-only")
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        pytest.skip("C Worker binary is supplied only by the native C build job")
    result = subprocess.run(
        [worker_path, "--self-test-com-port-normalizer"],
        capture_output=True, text=True, timeout=5,
    )
    assert result.returncode == 0, result.stderr
    assert result.stdout.strip() == "windows_com_port_normalizer=passed cases=9"


def test_compiled_c_worker_rejects_oversized_modbus_read_when_enabled():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    from avic_core.drivers.native_worker import NativeDriverWorker
    worker = NativeDriverWorker(
        [str(__import__("pathlib").Path(worker_path).resolve())],
        installation_id="install-c-modbus-bounds", project_id="project-c-modbus-bounds",
        station_id="station-c-modbus-bounds", driver_instance_id="driver-c-modbus-bounds",
        generation=1, timeout_seconds=5.0,
    )
    worker.start({
        "protocol": "modbus-tcp", "host": "127.0.0.1",
        "port": 502, "unit_id": 1, "timeout": 2.0,
    })
    try:
        with __import__("pytest").raises(RuntimeError):
            worker.read({
                "protocol": "modbus-tcp", "host": "127.0.0.1", "port": 502,
                "unit_id": 1, "timeout_ms": 2000,
                "function": 3, "address": 0, "count": 126,
            })
    finally:
        worker.close()


def test_compiled_c_worker_accepts_modbus_rtu_configuration_and_rejects_read_scope_mismatch():
    import pytest
    if os.name == "nt":
        pytest.skip("PTY descriptor scope test runs on Linux; Windows HANDLE inheritance is tested separately")
    worker_path = os.environ.get("AVIC_C_MODBUS_RTU_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    import os as os_module
    import pty
    import tty
    from pathlib import Path
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    master_fd, slave_fd = pty.openpty()
    serial_port = os_module.ttyname(slave_fd)
    tty.setraw(slave_fd)
    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu", project_id="project-c-modbus-rtu",
        station_id="station-c-modbus-rtu", driver_instance_id="driver-c-modbus-rtu",
        generation=1, timeout_seconds=5.0,
    )
    _start_native_worker_with_inherited_serial_fd(worker, {
        "protocol": "modbus-rtu",
        "serial_port": serial_port,
        "baud_rate": 9600,
        "parity": "E",
        "data_bits": 8,
        "stop_bits": 1,
        "unit_id": 7,
        "timeout": 1.5,
        "rts_mode": "none",
    }, slave_fd)
    try:
        with __import__("pytest").raises(NativeWorkerError, match="serial settings"):
            worker.read({
                "protocol": "modbus-rtu",
                "serial_port": serial_port,
                "baud_rate": 19200,
                "parity": "E",
                "data_bits": 8,
                "stop_bits": 1,
                "unit_id": 7,
                "timeout_ms": 1500,
                "function": 3,
                "address": 0,
                "count": 1,
            })
    finally:
        worker.close()
        os_module.close(master_fd)
        os_module.close(slave_fd)


def test_compiled_c_worker_rejects_rtu_start_without_supervisor_serial_handle():
    worker_path = os.environ.get("AVIC_C_MODBUS_RTU_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    from pathlib import Path
    import pytest
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu-no-lease",
        project_id="project-c-modbus-rtu-no-lease",
        station_id="station-c-modbus-rtu-no-lease",
        driver_instance_id="driver-c-modbus-rtu-no-lease",
        generation=1, timeout_seconds=5.0,
    )
    with pytest.raises(NativeWorkerError, match="inherited exclusive Supervisor serial handle"):
        worker.start({
            "protocol": "modbus-rtu",
            "serial_port": "/dev/avic-test-serial",
            "baud_rate": 9600,
            "parity": "N",
            "data_bits": 8,
            "stop_bits": 1,
            "unit_id": 7,
            "timeout": 1.5,
            **_test_runtime_data_plane(worker, [
                {"unit_id": 7, "function": 3, "address": 1, "point_id": "test.rtu.unmapped"},
            ]),
        })


def test_compiled_c_worker_rejects_invalid_modbus_rtu_configuration_when_enabled():
    worker_path = os.environ.get("AVIC_C_MODBUS_RTU_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    from pathlib import Path
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu-invalid", project_id="project-c-modbus-rtu-invalid",
        station_id="station-c-modbus-rtu-invalid", driver_instance_id="driver-c-modbus-rtu-invalid",
        generation=1, timeout_seconds=5.0,
    )
    with __import__("pytest").raises(NativeWorkerError, match="Invalid Modbus TCP/RTU configuration"):
        worker.start({
            "protocol": "modbus-rtu",
            "serial_port": "/dev/avic-test-serial",
            "baud_rate": 9600,
            "parity": "X",
            "data_bits": 8,
            "stop_bits": 1,
            "unit_id": 7,
            "timeout": 1.5,
        })
    worker.close()



def _start_native_worker_with_inherited_serial_fd(worker, config, serial_fd):
    """Test-only launcher: mimic the Supervisor's explicit Unix FD handoff."""
    import subprocess as subprocess_module
    from unittest.mock import patch

    original_popen = subprocess_module.Popen

    def popen_with_serial_fd(*args, **kwargs):
        env = dict(kwargs.get("env") or {})
        env["AVIC_WORKER_SERIAL_FD"] = str(serial_fd)
        kwargs["env"] = env
        pass_fds = set(kwargs.get("pass_fds", ()))
        pass_fds.add(serial_fd)
        kwargs["pass_fds"] = tuple(sorted(pass_fds))
        kwargs["close_fds"] = True
        return original_popen(*args, **kwargs)

    with patch.object(subprocess_module, "Popen", side_effect=popen_with_serial_fd):
        worker.start(config)

def test_compiled_c_worker_modbus_rtu_read_roundtrip_over_linux_pty_when_enabled():
    import pytest
    if os.name == "nt":
        pytest.skip("Linux PTY round-trip is exercised by the Linux native C job")
    worker_path = os.environ.get("AVIC_C_MODBUS_RTU_WORKER")
    if not worker_path:
        pytest.skip("C Worker binary is supplied only by the native C build job")

    import os as os_module
    import pty
    import select
    import time
    import tty
    from pathlib import Path
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    master_fd, slave_fd = pty.openpty()
    serial_port = os_module.ttyname(slave_fd)
    tty.setraw(slave_fd)
    # Keep the PTY slave open until the C Worker has opened it. Otherwise
    # the master can report EIO before the worker starts, and the simulator
    # exits without ever seeing the RTU request.

    def crc16(data: bytes) -> int:
        crc = 0xFFFF
        for byte in data:
            crc ^= byte
            for _ in range(8):
                crc = (crc >> 1) ^ (0xA001 if crc & 1 else 0)
        return crc

    simulator_error = []

    def simulator():
        try:
            ready, _, _ = select.select([master_fd], [], [], 5.0)
            if not ready:
                raise TimeoutError("RTU simulator did not receive a request")
            request = bytearray()
            while len(request) < 8:
                ready, _, _ = select.select([master_fd], [], [], 2.0)
                if not ready:
                    raise TimeoutError("RTU request frame was truncated")
                request.extend(os_module.read(master_fd, 8 - len(request)))
            if request[0] != 7 or request[1] != 3 or crc16(request[:-2]) != int.from_bytes(request[-2:], "little"):
                raise AssertionError(f"invalid Modbus RTU request: {bytes(request).hex()}")
            # Emulate the turnaround gap of a half-duplex RS-485 responder.
            # Sending immediately at the final request byte can race the
            # libmodbus serial write/receive transition on a PTY.
            time.sleep(0.05)
            body = bytes((7, 3, 2, 0x12, 0x34))
            crc = crc16(body)
            os_module.write(master_fd, body + crc.to_bytes(2, "little"))
        except Exception as exc:
            simulator_error.append(exc)

    simulator_thread = threading.Thread(target=simulator, daemon=True)
    simulator_thread.start()
    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu-pty", project_id="project-c-modbus-rtu-pty",
        station_id="station-c-modbus-rtu-pty", driver_instance_id="driver-c-modbus-rtu-pty",
        generation=1, timeout_seconds=5.0,
    )
    try:
        _start_native_worker_with_inherited_serial_fd(worker, {
            "protocol": "modbus-rtu", "serial_port": serial_port,
            "baud_rate": 9600, "parity": "N", "data_bits": 8,
            "stop_bits": 1, "unit_id": 7, "timeout": 1.5,
            **_test_runtime_data_plane(worker, [
                {"unit_id": 7, "function": 3, "address": 0, "point_id": "test.rtu.mapped"},
            ]),
        }, slave_fd)
        read_error = None
        try:
            worker.read({
                "protocol": "modbus-rtu", "serial_port": serial_port,
                "baud_rate": 9600, "parity": "N", "data_bits": 8,
                "stop_bits": 1, "unit_id": 7, "timeout_ms": 1500,
                "function": 3, "address": 0, "count": 1,
            })
        except NativeWorkerError as exc:
            read_error = exc

        # This fixture deliberately has no live Station Runtime at its Data
        # Plane endpoint. The simulator proves a valid RTU response was
        # received; the Worker must then fail closed rather than report a
        # successful read whose telemetry was not admitted by the Runtime.
        simulator_thread.join(timeout=3.5)
        assert not simulator_thread.is_alive(), "RTU simulator did not terminate"
        assert not simulator_error, f"RTU simulator rejected traffic: {simulator_error!r}"
        assert read_error is not None, "Worker accepted telemetry without Runtime admission"
        assert "Runtime rejected or did not admit" in str(read_error)
    finally:
        worker.close()
        os_module.close(slave_fd)
        os_module.close(master_fd)


def test_compiled_c_worker_waits_t35_after_bad_crc_before_next_rtu_request():
    import pytest
    if os.name == "nt":
        pytest.skip("Linux PTY timing test; Windows HANDLE RTU acceptance is tested separately")
    worker_path = os.environ.get("AVIC_C_MODBUS_RTU_WORKER")
    if not worker_path:
        pytest.skip("C Worker binary is supplied only by the native C build job")

    import os as os_module
    import pty
    import select
    import time
    import tty
    from pathlib import Path
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    master_fd, slave_fd = pty.openpty()
    serial_port = os_module.ttyname(slave_fd)
    tty.setraw(slave_fd)

    def crc16(data: bytes) -> int:
        crc = 0xFFFF
        for byte in data:
            crc ^= byte
            for _ in range(8):
                crc = (crc >> 1) ^ (0xA001 if crc & 1 else 0)
        return crc

    simulator_error = []
    second_request_gap = []

    def read_request(expected_unit: int) -> None:
        ready, _, _ = select.select([master_fd], [], [], 5.0)
        if not ready:
            raise TimeoutError(f"RTU Unit ID {expected_unit} request was not received")
        request = bytearray()
        while len(request) < 8:
            ready, _, _ = select.select([master_fd], [], [], 2.0)
            if not ready:
                raise TimeoutError("RTU request frame was truncated")
            request.extend(os_module.read(master_fd, 8 - len(request)))
        if (request[0] != expected_unit or request[1] != 3
                or crc16(request[:-2]) != int.from_bytes(request[-2:], "little")):
            raise AssertionError(f"invalid Modbus RTU request: {bytes(request).hex()}")

    def simulator():
        try:
            read_request(7)
            bad_body = bytes((7, 3, 2, 0x12, 0x34))
            bad_crc = crc16(bad_body) ^ 0x0001
            os_module.write(master_fd, bad_body + bad_crc.to_bytes(2, "little"))
            first_response_sent = time.monotonic()

            ready, _, _ = select.select([master_fd], [], [], 5.0)
            if not ready:
                raise TimeoutError("RTU retry request was not received")
            second_request_first_byte = time.monotonic()
            second_request_gap.append(second_request_first_byte - first_response_sent)
            request = bytearray(os_module.read(master_fd, 8))
            while len(request) < 8:
                ready, _, _ = select.select([master_fd], [], [], 2.0)
                if not ready:
                    raise TimeoutError("RTU retry request frame was truncated")
                request.extend(os_module.read(master_fd, 8 - len(request)))
            if (request[0] != 7 or request[1] != 3
                    or crc16(request[:-2]) != int.from_bytes(request[-2:], "little")):
                raise AssertionError(f"invalid Modbus RTU retry: {bytes(request).hex()}")

            time.sleep(0.05)
            good_body = bytes((7, 3, 2, 0x56, 0x78))
            good_crc = crc16(good_body)
            os_module.write(master_fd, good_body + good_crc.to_bytes(2, "little"))
        except Exception as exc:
            simulator_error.append(exc)

    simulator_thread = threading.Thread(target=simulator, daemon=True)
    simulator_thread.start()
    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu-t35-retry",
        project_id="project-c-modbus-rtu-t35-retry",
        station_id="station-c-modbus-rtu-t35-retry",
        driver_instance_id="driver-c-modbus-rtu-t35-retry",
        generation=1, timeout_seconds=5.0,
    )
    config = {
        "protocol": "modbus-rtu", "serial_port": serial_port,
        "baud_rate": 9600, "parity": "N", "data_bits": 8,
        "stop_bits": 1, "unit_id": 7, "timeout": 1.5,
        **_test_runtime_data_plane(worker, [
            {"unit_id": 7, "function": 3, "address": 0, "point_id": "test.rtu.t35.retry"},
        ]),
    }
    try:
        _start_native_worker_with_inherited_serial_fd(worker, config, slave_fd)
        with pytest.raises(NativeWorkerError):
            worker.read({
                "protocol": "modbus-rtu", "serial_port": serial_port,
                "baud_rate": 9600, "parity": "N", "data_bits": 8,
                "stop_bits": 1, "unit_id": 7, "timeout_ms": 1500,
                "function": 3, "address": 0, "count": 1,
            })
        # The second frame is valid, but this transport-only fixture has no
        # Runtime Data Plane listener. A protocol response must not be
        # surfaced as a successful acquisition without Runtime admission.
        with pytest.raises(NativeWorkerError, match="Runtime rejected or did not admit"):
            worker.read({
                "protocol": "modbus-rtu", "serial_port": serial_port,
                "baud_rate": 9600, "parity": "N", "data_bits": 8,
                "stop_bits": 1, "unit_id": 7, "timeout_ms": 1500,
                "function": 3, "address": 0, "count": 1,
            })
        simulator_thread.join(timeout=3.5)
        assert not simulator_thread.is_alive(), "RTU simulator did not terminate"
        assert not simulator_error, f"RTU simulator rejected traffic: {simulator_error!r}"
        assert second_request_gap, "RTU retry request timestamp was not captured"
        assert second_request_gap[0] >= 0.0045, (
            "Modbus RTU must observe at least t3.5 silence after a bad CRC "
            f"before retrying; observed {second_request_gap[0]:.6f}s"
        )
        # The valid retry frame was observed by the simulator, but this
        # transport-only fixture has no Runtime ingress listener. Its value
        # must not be reported as a successful acquisition.
    finally:
        worker.close()
        simulator_thread.join(timeout=1.0)
        os_module.close(slave_fd)
        os_module.close(master_fd)


def test_compiled_c_worker_enforces_rtu_unit_id_allowlist_when_enabled():
    import pytest
    if os.name == "nt":
        pytest.skip("PTY descriptor allowlist test runs on Linux; Windows HANDLE inheritance is tested separately")
    worker_path = os.environ.get("AVIC_C_MODBUS_RTU_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    import os as os_module
    import pty
    import tty
    from pathlib import Path
    import pytest
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    master_fd, slave_fd = pty.openpty()
    serial_port = os_module.ttyname(slave_fd)
    tty.setraw(slave_fd)
    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu-allowlist",
        project_id="project-c-modbus-rtu-allowlist",
        station_id="station-c-modbus-rtu-allowlist",
        driver_instance_id="driver-c-modbus-rtu-allowlist",
        generation=1, timeout_seconds=5.0,
    )
    _start_native_worker_with_inherited_serial_fd(worker, {
        "protocol": "modbus-rtu", "serial_port": serial_port,
        "baud_rate": 9600, "parity": "N", "data_bits": 8, "stop_bits": 1,
        "unit_id": 7, "unit_ids": [7, 8], "timeout": 1.0,
    }, slave_fd)
    try:
        with pytest.raises(NativeWorkerError, match="mismatched Modbus read parameters"):
            worker.read({
                "protocol": "modbus-rtu", "serial_port": serial_port,
                "baud_rate": 9600, "parity": "N", "data_bits": 8, "stop_bits": 1,
                "unit_id": 9, "timeout_ms": 1000, "function": 3, "address": 0, "count": 1,
            })
        assert worker.diagnostics()["process_alive"] is True
    finally:
        worker.close()
        os_module.close(master_fd)
        os_module.close(slave_fd)


def test_compiled_c_worker_reads_two_rtu_unit_ids_on_one_serial_session_when_enabled():
    import pytest
    if os.name == "nt":
        pytest.skip("Linux PTY multi-slave round-trip is exercised by the Linux native C job")
    worker_path = os.environ.get("AVIC_C_MODBUS_RTU_WORKER")
    if not worker_path:
        pytest.skip("C Worker binary is supplied only by the native C build job")

    import os as os_module
    import pty
    import select
    import time
    import tty
    from pathlib import Path
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    master_fd, slave_fd = pty.openpty()
    serial_port = os_module.ttyname(slave_fd)
    tty.setraw(slave_fd)

    def crc16(data: bytes) -> int:
        crc = 0xFFFF
        for byte in data:
            crc ^= byte
            for _ in range(8):
                crc = (crc >> 1) ^ (0xA001 if crc & 1 else 0)
        return crc

    simulator_error = []

    def simulator():
        try:
            for expected_unit, register in ((7, 0x1234), (8, 0x5678)):
                ready, _, _ = select.select([master_fd], [], [], 5.0)
                if not ready:
                    raise TimeoutError(f"RTU Unit ID {expected_unit} request was not received")
                request = bytearray()
                while len(request) < 8:
                    ready, _, _ = select.select([master_fd], [], [], 2.0)
                    if not ready:
                        raise TimeoutError(f"RTU Unit ID {expected_unit} frame was truncated")
                    request.extend(os_module.read(master_fd, 8 - len(request)))
                if (request[0] != expected_unit or request[1] != 3
                        or crc16(request[:-2]) != int.from_bytes(request[-2:], "little")):
                    raise AssertionError(f"invalid RTU request for Unit ID {expected_unit}: {bytes(request).hex()}")
                time.sleep(0.05)
                body = bytes((expected_unit, 3, 2, register >> 8, register & 0xFF))
                crc = crc16(body)
                os_module.write(master_fd, body + crc.to_bytes(2, "little"))
        except Exception as exc:
            simulator_error.append(exc)

    simulator_thread = threading.Thread(target=simulator, daemon=True)
    simulator_thread.start()
    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu-multi",
        project_id="project-c-modbus-rtu-multi",
        station_id="station-c-modbus-rtu-multi",
        driver_instance_id="driver-c-modbus-rtu-multi",
        generation=1, timeout_seconds=5.0,
    )
    try:
        _start_native_worker_with_inherited_serial_fd(worker, {
            "protocol": "modbus-rtu", "serial_port": serial_port,
            "baud_rate": 9600, "parity": "N", "data_bits": 8, "stop_bits": 1,
            "unit_id": 7, "unit_ids": [7, 8], "timeout": 1.5,
            **_test_runtime_data_plane(worker, [
                {"unit_id": 7, "function": 3, "address": 0, "point_id": "test.rtu7.mapped"},
                {"unit_id": 8, "function": 3, "address": 0, "point_id": "test.rtu8.mapped"},
            ]),
        }, slave_fd)
        def read(unit_id):
            return worker.read({
                "protocol": "modbus-rtu", "serial_port": serial_port,
                "baud_rate": 9600, "parity": "N", "data_bits": 8, "stop_bits": 1,
                "unit_id": unit_id, "timeout_ms": 1500,
                "function": 3, "address": 0, "count": 1,
            })

        # The PTY simulator validates both Unit ID requests and returns
        # independent values. The test Data Plane endpoint is intentionally
        # not served, so each decoded response must be rejected at ingress.
        with pytest.raises(NativeWorkerError, match="Runtime rejected or did not admit"):
            read(7)
        with pytest.raises(NativeWorkerError, match="Runtime rejected or did not admit"):
            read(8)
        with pytest.raises(NativeWorkerError, match="mismatched Modbus read parameters"):
            read(9)
        assert worker.diagnostics()["process_alive"] is True
    finally:
        worker.close()
        simulator_thread.join(timeout=2.0)
        os_module.close(master_fd)
        os_module.close(slave_fd)
    assert not simulator_error, simulator_error


def test_compiled_c_worker_rejects_duplicate_rtu_unit_ids_when_enabled():
    worker_path = os.environ.get("AVIC_C_MODBUS_RTU_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    from pathlib import Path
    import pytest
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu-duplicate",
        project_id="project-c-modbus-rtu-duplicate",
        station_id="station-c-modbus-rtu-duplicate",
        driver_instance_id="driver-c-modbus-rtu-duplicate",
        generation=1, timeout_seconds=5.0,
    )
    with pytest.raises(NativeWorkerError, match="Invalid Modbus TCP/RTU configuration"):
        worker.start({
            "protocol": "modbus-rtu", "serial_port": "/dev/avic-test-serial",
            "baud_rate": 9600, "parity": "N", "data_bits": 8, "stop_bits": 1,
            "unit_id": 7, "unit_ids": [7, 7], "timeout": 1.0,
        })
    worker.close()


def test_driver_manager_selects_dedicated_modbus_rtu_c_worker(tmp_path, monkeypatch):
    tcp_worker = tmp_path / ("avic-modbus-tcp-c-worker.exe" if os.name == "nt" else "avic-modbus-tcp-c-worker")
    rtu_worker = tmp_path / ("avic-modbus-rtu-c-worker.exe" if os.name == "nt" else "avic-modbus-rtu-c-worker")
    for executable in (tcp_worker, rtu_worker):
        executable.write_bytes(b"test placeholder")
        if os.name != "nt":
            executable.chmod(0o755)

    captured = {}

    class FakeCAdapter:
        def __init__(self, **kwargs):
            captured.update(kwargs)

    monkeypatch.setattr(manager_module, "NativeWorkerPointAdapter", FakeCAdapter)
    with CoreApplication(
        tmp_path / "data",
        c_modbus_tcp_worker_command=tcp_worker,
        c_modbus_rtu_worker_command=rtu_worker,
    ) as core:
        platform = Platform(name="AVIC Platform")
        project = Project(name="C Worker Project", platform_id=platform.id)
        station = Station(name="C Worker Station", project_id=project.id)
        core.repository.save(platform)
        core.repository.save(project)
        core.repository.save(station)
        instance = DriverInstance(
            name="Modbus RTU", station_id=station.id,
            driver_id="modbus-rtu", protocol="Modbus RTU",
            config={
                "engine": "c", "serial_port": "/dev/ttyUSB0",
                "baud_rate": 9600, "parity": "N", "data_bits": 8,
                "stop_bits": 1, "unit_id": 7, "timeout": 2.0,
                "bindings": [{
                    "point_id": "rtu-point-1", "function": 3,
                    "address": 0, "count": 1, "data_type": "uint16",
                }],
            },
        )
        core.repository.save(instance)
        core.driver_manager._build_modbus_rtu_adapter(core, instance)
        assert captured["worker_command"] == [str(rtu_worker.resolve())]
        assert captured["protocol"] == "modbus-rtu"
        assert captured["worker_mode"] == "C_LIBMODBUS_READ_ONLY"
        catalog = {item["driver_id"]: item for item in core.driver_manager.catalog()}
        assert catalog["modbus-rtu"]["c_engine_available"] is True
        assert catalog["modbus-tcp"]["c_engine_available"] is True


def test_modbus_worker_executables_fail_closed_on_cross_transport_profile():
    import pytest
    from pathlib import Path
    from avic_core.drivers.ipc import DriverEnvelope, encode_frame, read_frame

    profiles = [
        (os.environ.get("AVIC_C_MODBUS_WORKER"), "modbus-tcp", "modbus-rtu"),
        (os.environ.get("AVIC_C_MODBUS_RTU_WORKER"), "modbus-rtu", "modbus-tcp"),
    ]
    if any(not item[0] for item in profiles):
        pytest.skip("Both dedicated Modbus Worker binaries are supplied only by the native C build jobs")

    for worker_path, own_driver, foreign_driver in profiles:
        process = subprocess.Popen(
            [str(Path(worker_path).resolve())],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            bufsize=0,
        )
        scope = {
            "installation_id": "install-profile-test",
            "project_id": "project-profile-test",
            "station_id": "station-profile-test",
            "driver_instance_id": "driver-profile-test",
            "worker_id": str(uuid4()), "generation": 1,
        }

        def exchange(kind, sequence, payload):
            envelope = DriverEnvelope(
                contract="avic.driver.ipc", version=1, message_id=str(uuid4()),
                kind=kind, **scope, sequence=sequence,
                sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
                correlation_id=None, payload=payload,
            )
            process.stdin.write(encode_frame(envelope))
            process.stdin.flush()
            response = read_frame(process.stdout)
            assert response is not None, f"{own_driver} executable closed during {kind}"
            return response

        try:
            wrong_ready = exchange("initialize", 1, {
                "handshake_version": 1, "driver_id": foreign_driver,
            })
            assert wrong_ready.kind == "error"
            assert wrong_ready.payload["code"] == "DRIVER_ID_MISMATCH"

            ready = exchange("initialize", 2, {
                "handshake_version": 1, "driver_id": own_driver,
            })
            assert ready.kind == "ready"
            wrong_protocol = "modbus-rtu" if own_driver == "modbus-tcp" else "modbus-tcp"
            invalid_config = exchange("configure", 3, {"protocol": wrong_protocol})
            assert invalid_config.kind == "error"
            assert invalid_config.payload["code"] == "INVALID_CONFIGURATION"

            legacy = exchange("shutdown", 4, {})
            assert legacy.kind == "error"
            assert legacy.payload["code"] == "STOP_ACK_REQUIRED"
            assert process.poll() is None, "Legacy shutdown must not terminate a Modbus Worker"

            stop_id = str(uuid4())
            attempt_id = str(uuid4())
            stop_request = DriverEnvelope(
                contract="avic.driver.ipc", version=1, message_id=stop_id,
                kind="stop", **scope, sequence=5,
                sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
                correlation_id=None,
                payload={"stop_version": 1, "lifecycle_attempt_id": attempt_id},
            )
            process.stdin.write(encode_frame(stop_request))
            process.stdin.flush()
            stopped = read_frame(process.stdout)
            assert stopped is not None and stopped.kind == "stop_ack"
            assert stopped.correlation_id == stop_id
            assert stopped.payload == {"stop_version": 1, "lifecycle_attempt_id": attempt_id}
            assert process.poll() is None, "STOP ACK must precede process exit"
            assert process.stdin is not None
            process.stdin.close()
            assert read_frame(process.stdout) is None
            assert process.wait(timeout=3) == 0
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=3)
            for stream in (process.stdin, process.stdout, process.stderr):
                if stream is not None:
                    stream.close()


def test_compiled_modbus_workers_reject_unknown_config_fields_and_wrong_timeout_types():
    import pytest
    from pathlib import Path
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    cases = [
        (
            os.environ.get("AVIC_C_MODBUS_WORKER"),
            "modbus-tcp",
            {
                "protocol": "modbus-tcp", "host": "127.0.0.1",
                "port": 502, "unit_id": 1, "timeout": 1.0,
                "unreviewed_option": True,
            },
        ),
        (
            os.environ.get("AVIC_C_MODBUS_RTU_WORKER"),
            "modbus-rtu",
            {
                "protocol": "modbus-rtu", "serial_port": "/dev/avic-test-serial",
                "baud_rate": 9600, "parity": "N", "data_bits": 8,
                "stop_bits": 1, "unit_id": 7, "timeout": 1.0,
                "unreviewed_option": True,
            },
        ),
        (
            os.environ.get("AVIC_C_MODBUS_WORKER"),
            "modbus-tcp",
            {
                "protocol": "modbus-tcp", "host": "127.0.0.1",
                "port": 502, "unit_id": 1, "timeout": "1.0",
            },
        ),
    ]
    for worker_path, protocol, config in cases:
        if not worker_path:
            pytest.skip("Both dedicated Modbus Worker binaries are supplied only by the native C build jobs")
        worker = NativeDriverWorker(
            [str(Path(worker_path).resolve())],
            installation_id="install-strict-config-test",
            project_id="project-strict-config-test",
            station_id="station-strict-config-test",
            driver_instance_id=f"driver-{protocol}-strict-config",
            generation=1, timeout_seconds=5.0,
        )
        with pytest.raises(NativeWorkerError, match="Configuration contains unknown fields or timeout has an invalid type"):
            worker.start(config)
        worker.close()

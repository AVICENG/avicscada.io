from __future__ import annotations

import os
import pytest
import socketserver
import threading
import subprocess
from datetime import datetime, timezone
from uuid import uuid4

from avic_core.application import CoreApplication
from avic_core.domain.models import Platform, Project, Station
from avic_core.drivers import manager as manager_module
from avic_core.drivers.manager import DriverInstance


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



def test_compiled_c_worker_reads_modbus_tcp_register_range_when_enabled():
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
        from avic_core.drivers.native_worker import NativeDriverWorker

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
            response = worker.read({
                "protocol": "modbus-tcp", "host": host, "port": port,
                "unit_id": 7, "timeout_ms": 2000,
                "function": 3, "address": 7, "count": 3,
            })
            assert response["transport_ok"] is True
            assert response["result"]["function"] == 3
            assert response["result"]["values"] == [7, 8, 9]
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


def test_compiled_c_worker_reads_all_read_only_modbus_functions_when_enabled():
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
        from avic_core.drivers.native_worker import NativeDriverWorker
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
                response = worker.read({
                    "protocol": "modbus-tcp", "host": host, "port": port,
                    "unit_id": 7, "timeout_ms": 2000,
                    "function": function, "address": 0, "count": count,
                })
                assert response["transport_ok"] is True
                assert response["result"]["function"] == function
                assert response["result"]["values"] == expected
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
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    from pathlib import Path
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu", project_id="project-c-modbus-rtu",
        station_id="station-c-modbus-rtu", driver_instance_id="driver-c-modbus-rtu",
        generation=1, timeout_seconds=5.0,
    )
    worker.start({
        "protocol": "modbus-rtu",
        "serial_port": "/dev/avic-test-serial",
        "baud_rate": 9600,
        "parity": "E",
        "data_bits": 8,
        "stop_bits": 1,
        "unit_id": 7,
        "timeout": 1.5,
        "rts_mode": "none",
    })
    try:
        with __import__("pytest").raises(NativeWorkerError, match="serial settings"):
            worker.read({
                "protocol": "modbus-rtu",
                "serial_port": "/dev/avic-test-serial",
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


def test_compiled_c_worker_rejects_invalid_modbus_rtu_configuration_when_enabled():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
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


def test_compiled_c_worker_modbus_rtu_read_roundtrip_over_linux_pty_when_enabled():
    import pytest
    if os.name == "nt":
        pytest.skip("Linux PTY round-trip is exercised by the Linux native C job")
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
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
        worker.start({
            "protocol": "modbus-rtu", "serial_port": serial_port,
            "baud_rate": 9600, "parity": "N", "data_bits": 8,
            "stop_bits": 1, "unit_id": 7, "timeout": 1.5,
        })
        read_error = None
        response = None
        try:
            response = worker.read({
                "protocol": "modbus-rtu", "serial_port": serial_port,
                "baud_rate": 9600, "parity": "N", "data_bits": 8,
                "stop_bits": 1, "unit_id": 7, "timeout_ms": 1500,
                "function": 3, "address": 0, "count": 1,
            })
        except Exception as exc:
            read_error = exc

        # Always collect the simulator side before reporting the libmodbus
        # error. This distinguishes "no request", malformed request/CRC and
        # a valid request whose response was not accepted by the C worker.
        simulator_thread.join(timeout=3.5)
        assert not simulator_thread.is_alive(), "RTU simulator did not terminate"
        assert not simulator_error, f"RTU simulator rejected traffic: {simulator_error!r}"
        if read_error is not None:
            raise read_error
        assert response is not None
        assert response["transport_ok"] is True
        assert response["result"] == {"function": 3, "values": [0x1234]}
    finally:
        worker.close()
        os_module.close(slave_fd)
        os_module.close(master_fd)


def test_compiled_c_worker_enforces_rtu_unit_id_allowlist_when_enabled():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    from pathlib import Path
    import pytest
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-c-modbus-rtu-allowlist",
        project_id="project-c-modbus-rtu-allowlist",
        station_id="station-c-modbus-rtu-allowlist",
        driver_instance_id="driver-c-modbus-rtu-allowlist",
        generation=1, timeout_seconds=5.0,
    )
    worker.start({
        "protocol": "modbus-rtu", "serial_port": "/dev/avic-test-serial",
        "baud_rate": 9600, "parity": "N", "data_bits": 8, "stop_bits": 1,
        "unit_id": 7, "unit_ids": [7, 8], "timeout": 1.0,
    })
    try:
        with pytest.raises(NativeWorkerError, match="mismatched Modbus read parameters"):
            worker.read({
                "protocol": "modbus-rtu", "serial_port": "/dev/avic-test-serial",
                "baud_rate": 9600, "parity": "N", "data_bits": 8, "stop_bits": 1,
                "unit_id": 9, "timeout_ms": 1000, "function": 3, "address": 0, "count": 1,
            })
        assert worker.diagnostics()["process_alive"] is True
    finally:
        worker.close()


def test_compiled_c_worker_reads_two_rtu_unit_ids_on_one_serial_session_when_enabled():
    import pytest
    if os.name == "nt":
        pytest.skip("Linux PTY multi-slave round-trip is exercised by the Linux native C job")
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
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
        worker.start({
            "protocol": "modbus-rtu", "serial_port": serial_port,
            "baud_rate": 9600, "parity": "N", "data_bits": 8, "stop_bits": 1,
            "unit_id": 7, "unit_ids": [7, 8], "timeout": 1.5,
        })
        def read(unit_id):
            return worker.read({
                "protocol": "modbus-rtu", "serial_port": serial_port,
                "baud_rate": 9600, "parity": "N", "data_bits": 8, "stop_bits": 1,
                "unit_id": unit_id, "timeout_ms": 1500,
                "function": 3, "address": 0, "count": 1,
            })["result"]["values"]

        assert read(7) == [0x1234]
        assert read(8) == [0x5678]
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
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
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


def test_compiled_c_worker_reads_modbus_mei_device_identification_when_enabled():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    def recv_exact(sock, size):
        data = bytearray()
        while len(data) < size:
            chunk = sock.recv(size - len(data))
            if not chunk:
                raise ConnectionError("client closed Modbus MEI test socket")
            data.extend(chunk)
        return bytes(data)

    class DeviceIdentificationHandler(socketserver.BaseRequestHandler):
        def handle(self):
            try:
                header = recv_exact(self.request, 7)
                tid, protocol_id = header[:2], header[2:4]
                length, unit_id = int.from_bytes(header[4:6], "big"), header[6]
                if protocol_id != b"\x00\x00" or length != 5:
                    return
                pdu = recv_exact(self.request, length - 1)
                if pdu != b"\x2b\x0e\x01\x00":
                    return
                objects = (
                    b"\x00\x0dACME Controls"
                    b"\x01\x06AHU-42"
                    b"\x02\x06v1.2.3"
                )
                response_pdu = b"\x2b\x0e\x01\x01\x00\x00\x03" + objects
                response = (
                    tid + b"\x00\x00"
                    + (len(response_pdu) + 1).to_bytes(2, "big")
                    + bytes((unit_id,)) + response_pdu
                )
                self.request.sendall(response)
            except (OSError, ConnectionError):
                return

    class ModbusSimulator(socketserver.ThreadingTCPServer):
        allow_reuse_address = True
        daemon_threads = True
        request_queue_size = 8

    with ModbusSimulator(("127.0.0.1", 0), DeviceIdentificationHandler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        host, port = server.server_address
        from pathlib import Path
        from avic_core.drivers.native_worker import NativeDriverWorker
        worker = NativeDriverWorker(
            [str(Path(worker_path).resolve())],
            installation_id="install-mei-test", project_id="project-mei-test",
            station_id="station-mei-test", driver_instance_id="driver-mei-test",
            generation=1, timeout_seconds=5.0,
        )
        try:
            worker.start({
                "protocol": "modbus-tcp", "host": host,
                "port": port, "unit_id": 7, "timeout": 2.0,
            })
            result = worker.read_device_identification({
                "protocol": "modbus-tcp", "host": host, "port": port,
                "unit_id": 7, "timeout_ms": 2000, "read_code": 1,
            })
            assert result["result"]["unit_id"] == 7
            assert result["result"]["read_code"] == 1
            assert result["result"]["pages"] == 1
            assert result["result"]["objects"] == [
                {"object_id": 0, "value": "ACME Controls"},
                {"object_id": 1, "value": "AHU-42"},
                {"object_id": 2, "value": "v1.2.3"},
            ]
        finally:
            worker.close()
            server.shutdown()
            thread.join(timeout=2)

def test_compiled_c_worker_reads_multi_page_modbus_mei_identification_when_enabled():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    def recv_exact(sock, size):
        data = bytearray()
        while len(data) < size:
            chunk = sock.recv(size - len(data))
            if not chunk:
                raise ConnectionError("client closed Modbus MEI socket")
            data.extend(chunk)
        return bytes(data)

    class MultiPageHandler(socketserver.BaseRequestHandler):
        def handle(self):
            try:
                for page in range(2):
                    header = recv_exact(self.request, 7)
                    tid, proto = header[:2], header[2:4]
                    length, unit = int.from_bytes(header[4:6], "big"), header[6]
                    if proto != b"\x00\x00" or length != 5:
                        return
                    pdu = recv_exact(self.request, length - 1)
                    cursor = 0 if page == 0 else 1
                    if pdu != bytes((0x2B, 0x0E, 0x01, cursor)):
                        return
                    if page == 0:
                        body = b"\x2b\x0e\x01\x01\xff\x01\x01\x00\x0dACME Controls"
                    else:
                        body = b"\x2b\x0e\x01\x01\x00\x00\x02\x01\x06AHU-42\x02\x06v1.2.3"
                    self.request.sendall(tid + b"\x00\x00" +
                        (len(body) + 1).to_bytes(2, "big") + bytes((unit,)) + body)
            except (OSError, ConnectionError):
                return

    class Server(socketserver.ThreadingTCPServer):
        allow_reuse_address = True
        daemon_threads = True

    with Server(("127.0.0.1", 0), MultiPageHandler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        host, port = server.server_address
        from pathlib import Path
        from avic_core.drivers.native_worker import NativeDriverWorker
        worker = NativeDriverWorker([str(Path(worker_path).resolve())],
            installation_id="install-mei-multipage", project_id="project-mei-multipage",
            station_id="station-mei-multipage", driver_instance_id="driver-mei-multipage",
            generation=1, timeout_seconds=5.0)
        try:
            worker.start({"protocol": "modbus-tcp", "host": host, "port": port,
                          "unit_id": 7, "timeout": 2.0})
            result = worker.read_device_identification({
                "protocol": "modbus-tcp", "host": host, "port": port,
                "unit_id": 7, "timeout_ms": 2000, "read_code": 1,
            })["result"]
            assert result["pages"] == 2
            assert result["objects"] == [
                {"object_id": 0, "value": "ACME Controls"},
                {"object_id": 1, "value": "AHU-42"},
                {"object_id": 2, "value": "v1.2.3"},
            ]
        finally:
            worker.close()
            server.shutdown()
            thread.join(timeout=2)



def test_compiled_c_worker_classifies_modbus_mei_exception_when_enabled():
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        import pytest
        pytest.skip("C Worker binary is supplied only by the native C build job")

    def recv_exact(sock, size):
        data = bytearray()
        while len(data) < size:
            chunk = sock.recv(size - len(data))
            if not chunk:
                raise ConnectionError("client closed Modbus exception socket")
            data.extend(chunk)
        return bytes(data)

    class ExceptionHandler(socketserver.BaseRequestHandler):
        def handle(self):
            try:
                header = recv_exact(self.request, 7)
                tid, proto = header[:2], header[2:4]
                length, unit = int.from_bytes(header[4:6], "big"), header[6]
                if proto != b"\x00\x00" or length != 5:
                    return
                pdu = recv_exact(self.request, length - 1)
                if pdu != b"\x2b\x0e\x01\x00":
                    return
                body = b"\xab\x01"
                self.request.sendall(tid + b"\x00\x00" +
                    (len(body) + 1).to_bytes(2, "big") + bytes((unit,)) + body)
            except (OSError, ConnectionError):
                return

    class Server(socketserver.ThreadingTCPServer):
        allow_reuse_address = True
        daemon_threads = True

    with Server(("127.0.0.1", 0), ExceptionHandler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        host, port = server.server_address
        from pathlib import Path
        import pytest
        from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError
        worker = NativeDriverWorker([str(Path(worker_path).resolve())],
            installation_id="install-mei-exception", project_id="project-mei-exception",
            station_id="station-mei-exception", driver_instance_id="driver-mei-exception",
            generation=1, timeout_seconds=5.0)
        try:
            worker.start({"protocol": "modbus-tcp", "host": host, "port": port,
                          "unit_id": 7, "timeout": 2.0})
            with pytest.raises(NativeWorkerError, match="Modbus exception for MEI"):
                worker.read_device_identification({
                    "protocol": "modbus-tcp", "host": host, "port": port,
                    "unit_id": 7, "timeout_ms": 2000, "read_code": 1,
                })
        finally:
            worker.close()
            server.shutdown()
            thread.join(timeout=2)




def test_compiled_c_worker_reads_modbus_rtu_mei_device_identification_over_linux_pty_when_enabled():
    import pytest
    if os.name == "nt":
        pytest.skip("Linux PTY MEI round-trip is exercised by the Linux native C job")
    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        pytest.skip("C Worker binary is supplied only by the native C build job")

    import os as os_module
    import pty
    import select
    import time
    import tty
    from pathlib import Path
    from avic_core.drivers.native_worker import NativeDriverWorker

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
            ready, _, _ = select.select([master_fd], [], [], 5.0)
            if not ready:
                raise TimeoutError("RTU MEI simulator did not receive a request")
            request = bytearray()
            while len(request) < 7:
                ready, _, _ = select.select([master_fd], [], [], 2.0)
                if not ready:
                    raise TimeoutError("RTU MEI request frame was truncated")
                request.extend(os_module.read(master_fd, 7 - len(request)))
            if (request[:5] != bytes((7, 0x2B, 0x0E, 1, 0))
                    or crc16(request[:-2]) != int.from_bytes(request[-2:], "little")):
                raise AssertionError(f"invalid RTU MEI request/CRC: {bytes(request).hex()}")

            # Unit, function, MEI type, read code, conformity, more-follows,
            # next-object-id, object-count, then object-id/length/value tuples.
            body = (bytes((7, 0x2B, 0x0E, 1, 1, 0, 0, 3))
                    + b"\x00\x0dACME Controls"
                    + b"\x01\x06AHU-42"
                    + b"\x02\x06v1.2.3")
            response = body + crc16(body).to_bytes(2, "little")
            time.sleep(0.05)
            os_module.write(master_fd, response)
        except Exception as exc:
            simulator_error.append(exc)

    thread = threading.Thread(target=simulator, daemon=True)
    thread.start()
    worker = NativeDriverWorker(
        [str(Path(worker_path).resolve())],
        installation_id="install-mei-rtu-pty", project_id="project-mei-rtu-pty",
        station_id="station-mei-rtu-pty", driver_instance_id="driver-mei-rtu-pty",
        generation=1, timeout_seconds=5.0,
    )
    try:
        worker.start({
            "protocol": "modbus-rtu", "serial_port": serial_port,
            "baud_rate": 9600, "parity": "N", "data_bits": 8,
            "stop_bits": 1, "unit_id": 7, "unit_ids": [7], "timeout": 1.5,
        })
        read_error = None
        result = None
        try:
            result = worker.read_device_identification({
                "protocol": "modbus-rtu", "serial_port": serial_port,
                "baud_rate": 9600, "parity": "N", "data_bits": 8,
                "stop_bits": 1, "unit_id": 7, "timeout_ms": 1500,
                "read_code": 1,
            })
        except Exception as exc:
            read_error = exc
        thread.join(timeout=3.5)
        assert not thread.is_alive(), "RTU MEI simulator did not terminate"
        assert not simulator_error, f"RTU MEI simulator rejected traffic: {simulator_error!r}"
        if read_error is not None:
            raise read_error
        assert result is not None
        assert result["result"]["unit_id"] == 7
        assert result["result"]["pages"] == 1
        assert result["result"]["objects"] == [
            {"object_id": 0, "value": "ACME Controls"},
            {"object_id": 1, "value": "AHU-42"},
            {"object_id": 2, "value": "v1.2.3"},
        ]
    finally:
        worker.close()
        thread.join(timeout=1.0)
        os_module.close(slave_fd)
        os_module.close(master_fd)



@pytest.mark.parametrize(
    ("response_pdu", "expected_error"),
    [
        # Duplicate object identifiers must not silently overwrite identity data.
        (b"\\x2b\\x0e\\x01\\x01\\x00\\x00\\x02"
         b"\\x00\\x03ABC\\x00\\x03XYZ",
         "Duplicate object identifier"),
        # A continuation cursor must advance; otherwise a device can loop the scan.
        (b"\\x2b\\x0e\\x01\\x01\\xff\\x00\\x01"
         b"\\x00\\x03ABC",
         "continuation cursor did not advance"),
        # Object length must fit inside the received PDU.
        (b"\\x2b\\x0e\\x01\\x01\\x00\\x00\\x01"
         b"\\x00\\x08ABC",
         "Truncated/excessive object data"),
    ],
)
def test_compiled_c_worker_rejects_malformed_modbus_mei_object_pages_when_enabled(
    response_pdu, expected_error
):
    import os
    import socketserver
    import threading
    from pathlib import Path
    import pytest
    from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

    worker_path = os.environ.get("AVIC_C_MODBUS_WORKER")
    if not worker_path:
        pytest.skip("C Worker binary is supplied only by the native C build job")

    def recv_exact(sock, size):
        data = bytearray()
        while len(data) < size:
            chunk = sock.recv(size - len(data))
            if not chunk:
                raise ConnectionError("client closed malformed MEI test socket")
            data.extend(chunk)
        return bytes(data)

    class MalformedMeiHandler(socketserver.BaseRequestHandler):
        def handle(self):
            try:
                header = recv_exact(self.request, 7)
                transaction_id, protocol_id = header[:2], header[2:4]
                length, unit_id = int.from_bytes(header[4:6], "big"), header[6]
                if protocol_id != b"\\x00\\x00" or length != 5:
                    return
                request_pdu = recv_exact(self.request, length - 1)
                if request_pdu != b"\\x2b\\x0e\\x01\\x00":
                    return
                self.request.sendall(
                    transaction_id + b"\\x00\\x00"
                    + (len(response_pdu) + 1).to_bytes(2, "big")
                    + bytes((unit_id,)) + response_pdu
                )
            except (OSError, ConnectionError):
                return

    class Server(socketserver.ThreadingTCPServer):
        allow_reuse_address = True
        daemon_threads = True

    with Server(("127.0.0.1", 0), MalformedMeiHandler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        host, port = server.server_address
        worker = NativeDriverWorker(
            [str(Path(worker_path).resolve())],
            installation_id="install-mei-malformed",
            project_id="project-mei-malformed",
            station_id="station-mei-malformed",
            driver_instance_id="driver-mei-malformed",
            generation=1,
            timeout_seconds=5.0,
        )
        try:
            worker.start({
                "protocol": "modbus-tcp", "host": host, "port": port,
                "unit_id": 7, "timeout": 2.0,
            })
            with pytest.raises(NativeWorkerError, match=expected_error):
                worker.read_device_identification({
                    "protocol": "modbus-tcp", "host": host, "port": port,
                    "unit_id": 7, "timeout_ms": 2000, "read_code": 1,
                })
        finally:
            worker.close()
            server.shutdown()
            thread.join(timeout=2)

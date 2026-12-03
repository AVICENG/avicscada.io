import json
import socket
import struct
import sys
import tempfile
import threading
import time
from pathlib import Path
from uuid import uuid4

import pytest

from avic_core.runtime_host import (
    HostControlClientError,
    HostControlProtocolError,
    HostControlRemoteError,
    UnixHostControlClient,
)


pytestmark = pytest.mark.skipif(
    sys.platform != "linux" or not hasattr(socket, "AF_UNIX"),
    reason="This client targets the Linux Runtime Host UDS endpoint",
)


def _recv_exact(connection, length):
    data = bytearray()
    while len(data) < length:
        chunk = connection.recv(length - len(data))
        if not chunk:
            raise EOFError("truncated test request")
        data.extend(chunk)
    return bytes(data)


def _start_peer(response_factory, *, hold_open=None):
    socket_path = Path(tempfile.gettempdir()) / f"avic-hc-{uuid4().hex[:12]}.sock"
    listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    listener.bind(str(socket_path))
    listener.listen(1)
    captured = {}

    def serve():
        try:
            connection, _ = listener.accept()
            with connection:
                header = _recv_exact(connection, 4)
                length = struct.unpack("!I", header)[0]
                captured["request"] = json.loads(_recv_exact(connection, length).decode("utf-8"))
                response = response_factory(captured["request"])
                if response is not None:
                    body = json.dumps(response, separators=(",", ":")).encode("utf-8")
                    connection.sendall(struct.pack("!I", len(body)) + body)
                if hold_open is not None:
                    hold_open.wait(timeout=2)
        finally:
            listener.close()
            socket_path.unlink(missing_ok=True)

    thread = threading.Thread(target=serve, daemon=True)
    thread.start()
    return socket_path, thread, captured


def _success(request, result):
    return {
        "contract": "avic.runtime.host",
        "version": 1,
        "request_id": request["request_id"],
        "ok": True,
        "result": result,
    }


def test_ping_sends_host_control_v1_frame_and_checks_correlation():
    path, thread, captured = _start_peer(
        lambda request: _success(request, {"service": "avic.runtime.host", "api_version": 1})
    )
    result = UnixHostControlClient(path).ping()
    thread.join(timeout=2)

    assert result == {"service": "avic.runtime.host", "api_version": 1}
    request = captured["request"]
    assert request["contract"] == "avic.runtime.host"
    assert request["version"] == 1
    assert request["operation"] == "ping"
    assert request["payload"] == {}
    assert len(request["request_id"]) == 32


def test_list_workers_and_worker_status_use_strict_payloads():
    path, thread, captured = _start_peer(
        lambda request: _success(request, [{"worker_id": "modbus-a", "state": "ready"}])
    )
    assert UnixHostControlClient(path).list_workers() == [
        {"worker_id": "modbus-a", "state": "ready"}
    ]
    thread.join(timeout=2)
    assert captured["request"]["operation"] == "list_workers"
    assert captured["request"]["payload"] == {}

    path, thread, captured = _start_peer(
        lambda request: _success(request, {"worker_id": "bacnet-a", "state": "starting"})
    )
    result = UnixHostControlClient(path).worker_status("bacnet-a")
    thread.join(timeout=2)
    assert result["state"] == "starting"
    assert captured["request"]["operation"] == "worker_status"
    assert captured["request"]["payload"] == {"worker_id": "bacnet-a"}


def test_remote_error_is_preserved_as_a_structured_code():
    def response(request):
        return {
            "contract": "avic.runtime.host",
            "version": 1,
            "request_id": request["request_id"],
            "ok": False,
            "error": {"code": "worker_not_found"},
        }

    path, thread, _ = _start_peer(response)
    with pytest.raises(HostControlRemoteError) as error:
        UnixHostControlClient(path).worker_status("missing")
    thread.join(timeout=2)
    assert error.value.code == "worker_not_found"


def test_rejects_mismatched_request_id_and_unknown_response_fields():
    path, thread, _ = _start_peer(
        lambda request: {
            **_success(request, {}),
            "request_id": "wrong-correlation",
        }
    )
    with pytest.raises(HostControlProtocolError):
        UnixHostControlClient(path).ping()
    thread.join(timeout=2)

    path, thread, _ = _start_peer(
        lambda request: {
            **_success(request, {}),
            "debug": "must-not-be-accepted",
        }
    )
    with pytest.raises(HostControlProtocolError):
        UnixHostControlClient(path).ping()
    thread.join(timeout=2)


def test_rejects_oversized_response_before_body_read():
    # A raw peer advertises an oversized body without sending body bytes.
    socket_path = Path(tempfile.gettempdir()) / f"avic-hc-{uuid4().hex[:12]}.sock"
    listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    listener.bind(str(socket_path))
    listener.listen(1)

    def serve_oversized():
        try:
            connection, _ = listener.accept()
            with connection:
                header = _recv_exact(connection, 4)
                length = struct.unpack("!I", header)[0]
                _recv_exact(connection, length)
                connection.sendall(struct.pack("!I", 65537))
        finally:
            listener.close()
            socket_path.unlink(missing_ok=True)

    thread = threading.Thread(target=serve_oversized, daemon=True)
    thread.start()
    with pytest.raises(HostControlProtocolError):
        UnixHostControlClient(socket_path).ping()
    thread.join(timeout=2)


def test_transport_timeout_is_reported_without_automatic_retry():
    release = threading.Event()
    path, thread, _ = _start_peer(lambda request: None, hold_open=release)
    started = time.monotonic()
    with pytest.raises(HostControlClientError):
        UnixHostControlClient(path, timeout=0.05).ping()
    assert time.monotonic() - started < 1
    release.set()
    thread.join(timeout=2)


def test_worker_id_is_validated_before_opening_transport():
    client = UnixHostControlClient("/tmp/avic-runtime-host.sock")
    for value in ("", " " * 3, "x" * 129, "bad\nworker"):
        with pytest.raises(ValueError):
            client.worker_status(value)


def _success_v2(request, result):
    return {
        "contract": "avic.runtime.host",
        "version": 2,
        "request_id": request["request_id"],
        "ok": True,
        "result": result,
    }


def test_worker_lifecycle_commands_use_v2_and_only_send_registered_worker_id():
    path, thread, captured = _start_peer(
        lambda request: _success_v2(
            request, {"worker_id": request["payload"]["worker_id"], "state": "starting"}
        )
    )
    result = UnixHostControlClient(path).start_worker("driver-instance-001")
    thread.join(timeout=2)
    assert result == {"worker_id": "driver-instance-001", "state": "starting"}
    request = captured["request"]
    assert request["version"] == 2
    assert request["operation"] == "start_worker"
    assert request["payload"] == {"worker_id": "driver-instance-001"}

    path, thread, captured = _start_peer(
        lambda request: _success_v2(
            request, {"worker_id": request["payload"]["worker_id"], "state": "stopped"}
        )
    )
    result = UnixHostControlClient(path).stop_worker("driver-instance-001")
    thread.join(timeout=2)
    assert result["state"] == "stopped"
    assert captured["request"]["version"] == 2
    assert captured["request"]["operation"] == "stop_worker"
    assert captured["request"]["payload"] == {"worker_id": "driver-instance-001"}


def test_worker_lifecycle_rejects_invalid_id_before_connecting():
    client = UnixHostControlClient("/tmp/avic-runtime-host.sock")
    for value in ("", " " * 3, "x" * 129, "bad\nworker"):
        with pytest.raises(ValueError):
            client.start_worker(value)
        with pytest.raises(ValueError):
            client.stop_worker(value)


def test_worker_lifecycle_checks_v2_response_version():
    path, thread, _ = _start_peer(
        lambda request: _success(request, {"worker_id": "w1", "state": "starting"})
    )
    with pytest.raises(HostControlProtocolError):
        UnixHostControlClient(path).start_worker("w1")
    thread.join(timeout=2)



def test_driver_instance_registration_uses_strict_v2_descriptor():
    descriptor = {
        "profile_id": "modbus-tcp",
        "installation_id": "install-1",
        "project_id": "project-1",
        "station_id": "station-1",
        "driver_instance_id": "modbus-main",
        "generation": 4,
        "config_schema_version": 1,
        "config": {"host": "127.0.0.1", "port": 502},
    }
    path, thread, captured = _start_peer(
        lambda request: _success_v2(
            request,
            {
                "disposition": "registered",
                "worker_id": "host-derived-worker-id",
                "artifact_generation": 4,
                "runtime_generation": None,
                "runtime_generation_authority": "rust_supervisor_on_start",
            },
        )
    )
    result = UnixHostControlClient(path).register_driver_instance(descriptor)
    thread.join(timeout=2)
    assert result["disposition"] == "registered"
    request = captured["request"]
    assert request["version"] == 2
    assert request["operation"] == "register_driver_instance"
    assert request["payload"] == {"descriptor": descriptor}


def test_driver_instance_start_is_host_owned_and_remote_fail_closed_is_preserved():
    def rejected(request):
        return {
            "contract": "avic.runtime.host",
            "version": 2,
            "request_id": request["request_id"],
            "ok": False,
            "error": {"code": "driver_instance_start_requires_verified_process_lifecycle"},
        }

    path, thread, captured = _start_peer(rejected)
    client = UnixHostControlClient(path)
    with pytest.raises(HostControlRemoteError) as error:
        client.start_driver_instance(
            installation_id="install-1",
            project_id="project-1",
            station_id="station-1",
            driver_instance_id="modbus-main",
        )
    thread.join(timeout=2)
    assert error.value.code == "driver_instance_start_requires_verified_process_lifecycle"
    assert captured["request"]["version"] == 2
    assert captured["request"]["operation"] == "start_driver_instance"
    assert captured["request"]["payload"] == {
        "installation_id": "install-1",
        "project_id": "project-1",
        "station_id": "station-1",
        "driver_instance_id": "modbus-main",
    }


def test_driver_instance_descriptor_rejects_untrusted_launch_fields_and_bad_generation():
    client = UnixHostControlClient("/tmp/avic-runtime-host.sock")
    descriptor = {
        "profile_id": "modbus-tcp",
        "installation_id": "install-1",
        "project_id": "project-1",
        "station_id": "station-1",
        "driver_instance_id": "modbus-main",
        "generation": 1,
        "config_schema_version": 1,
        "config": {"host": "127.0.0.1", "port": 502},
    }
    with pytest.raises(ValueError):
        client.register_driver_instance({**descriptor, "executable": "/tmp/evil"})
    with pytest.raises(ValueError):
        client.register_driver_instance({**descriptor, "generation": True})
    with pytest.raises(ValueError):
        client.register_driver_instance({**descriptor, "config": {"password": "no-secrets"}})

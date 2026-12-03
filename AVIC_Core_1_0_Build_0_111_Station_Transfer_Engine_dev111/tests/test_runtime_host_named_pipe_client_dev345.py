import json
import struct

import pytest

from avic_core.runtime_host import named_pipe_client


def _client(monkeypatch, response_version=2):
    monkeypatch.setattr(named_pipe_client.os, "name", "nt")
    captured = {}
    response_body = {}

    def open_pipe(_name, _deadline):
        return 123

    def write_exact(_handle, frame, _deadline):
        length = struct.unpack("!I", frame[:4])[0]
        request = json.loads(frame[4:4 + length].decode("utf-8"))
        captured["request"] = request
        response = {
            "contract": "avic.runtime.host",
            "version": response_version,
            "request_id": request["request_id"],
            "ok": True,
            "result": {"worker_id": request["payload"]["worker_id"], "state": "starting"},
        }
        response_body["body"] = json.dumps(response, separators=(",", ":")).encode("utf-8")

    def read_exact(_handle, length, _deadline):
        if length == 4:
            return struct.pack("!I", len(response_body["body"]))
        return response_body["body"]

    class Kernel:
        @staticmethod
        def CloseHandle(_handle):
            return 1

    monkeypatch.setattr(named_pipe_client, "_open_pipe", open_pipe)
    monkeypatch.setattr(named_pipe_client, "_write_exact", write_exact)
    monkeypatch.setattr(named_pipe_client, "_read_exact", read_exact)
    monkeypatch.setattr(named_pipe_client, "_kernel32", lambda: Kernel())
    return named_pipe_client.WindowsNamedPipeHostControlClient(
        r"\\.\pipe\avic-runtime-host-installation"
    ), captured


def test_windows_pipe_client_accepts_only_local_avic_pipe_name(monkeypatch):
    monkeypatch.setattr(named_pipe_client.os, "name", "nt")
    with pytest.raises(ValueError):
        named_pipe_client.WindowsNamedPipeHostControlClient(r"\\remote\pipe\avic-runtime-host-x")
    with pytest.raises(ValueError):
        named_pipe_client.WindowsNamedPipeHostControlClient(r"\\.\pipe\other-service")
    client = named_pipe_client.WindowsNamedPipeHostControlClient(
        r"\\.\pipe\avic-runtime-host-installation"
    )
    assert client.timeout == 5.0


def test_windows_pipe_client_sends_v2_start_by_registered_worker_id(monkeypatch):
    client, captured = _client(monkeypatch)
    result = client.start_worker("driver-instance-001")
    assert result == {"worker_id": "driver-instance-001", "state": "starting"}
    assert captured["request"]["version"] == 2
    assert captured["request"]["operation"] == "start_worker"
    assert captured["request"]["payload"] == {"worker_id": "driver-instance-001"}


def test_windows_pipe_client_rejects_response_version_mismatch(monkeypatch):
    client, _ = _client(monkeypatch, response_version=1)
    with pytest.raises(named_pipe_client.HostControlProtocolError):
        client.start_worker("driver-instance-001")


def test_windows_pipe_client_validates_worker_id_before_io(monkeypatch):
    client, captured = _client(monkeypatch)
    with pytest.raises(ValueError):
        client.stop_worker("bad\nworker")
    assert "request" not in captured



def test_windows_pipe_client_registers_driver_instance_with_v2_descriptor(monkeypatch):
    monkeypatch.setattr(named_pipe_client.os, "name", "nt")
    captured = {}
    response_body = {}

    def write_exact(_handle, frame, _deadline):
        length = struct.unpack("!I", frame[:4])[0]
        request = json.loads(frame[4:4 + length].decode("utf-8"))
        captured["request"] = request
        response = {
            "contract": "avic.runtime.host",
            "version": 2,
            "request_id": request["request_id"],
            "ok": True,
            "result": {"disposition": "registered", "artifact_generation": 2},
        }
        response_body["body"] = json.dumps(response, separators=(",", ":")).encode("utf-8")

    def read_exact(_handle, length, _deadline):
        return struct.pack("!I", len(response_body["body"])) if length == 4 else response_body["body"]

    class Kernel:
        @staticmethod
        def CloseHandle(_handle):
            return 1

    monkeypatch.setattr(named_pipe_client, "_open_pipe", lambda _name, _deadline: 123)
    monkeypatch.setattr(named_pipe_client, "_write_exact", write_exact)
    monkeypatch.setattr(named_pipe_client, "_read_exact", read_exact)
    monkeypatch.setattr(named_pipe_client, "_kernel32", lambda: Kernel())

    client = named_pipe_client.WindowsNamedPipeHostControlClient(
        r"\\.\pipe\avic-runtime-host-installation"
    )
    descriptor = {
        "profile_id": "bacnet-ip",
        "installation_id": "install-1",
        "project_id": "project-1",
        "station_id": "station-1",
        "driver_instance_id": "bacnet-main",
        "generation": 2,
        "config_schema_version": 1,
        "config": {"device_instance": 1001},
    }
    result = client.register_driver_instance(descriptor)
    assert result == {"disposition": "registered", "artifact_generation": 2}
    assert captured["request"]["version"] == 2
    assert captured["request"]["operation"] == "register_driver_instance"
    assert captured["request"]["payload"] == {"descriptor": descriptor}


def test_windows_pipe_client_rejects_secret_config_before_transport(monkeypatch):
    monkeypatch.setattr(named_pipe_client.os, "name", "nt")
    client, captured = _client(monkeypatch)
    descriptor = {
        "profile_id": "bacnet-ip",
        "installation_id": "install-1",
        "project_id": "project-1",
        "station_id": "station-1",
        "driver_instance_id": "bacnet-main",
        "generation": 1,
        "config_schema_version": 1,
        "config": {"password": "must-not-cross-ipc"},
    }
    with pytest.raises(ValueError):
        client.register_driver_instance(descriptor)
    assert "request" not in captured

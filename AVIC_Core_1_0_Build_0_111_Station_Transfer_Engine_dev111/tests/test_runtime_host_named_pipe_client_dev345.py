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



_SCOPE = {
    "installation_id": "install-a",
    "project_id": "project-a",
    "station_id": "station-a",
    "driver_instance_id": "bacnet-main",
}


def test_windows_pipe_client_sends_v2_driver_instance_start(monkeypatch):
    client, captured = _client(monkeypatch)
    result = client.start_driver_instance(_SCOPE)
    assert result == {"worker_id": "bacnet-main", "state": "starting"}
    assert captured["request"]["version"] == 2
    assert captured["request"]["operation"] == "start_driver_instance"
    assert captured["request"]["payload"] == _SCOPE


def test_windows_pipe_client_rejects_response_version_mismatch(monkeypatch):
    client, _ = _client(monkeypatch, response_version=1)
    with pytest.raises(named_pipe_client.HostControlProtocolError):
        client.start_driver_instance(_SCOPE)


def test_windows_pipe_client_validates_scope_before_io(monkeypatch):
    client, captured = _client(monkeypatch)
    with pytest.raises(ValueError):
        client.stop_driver_instance({"station_id": "missing-scope"})
    assert "request" not in captured


def test_windows_pipe_client_rejects_legacy_worker_lifecycle_without_io(monkeypatch):
    client, captured = _client(monkeypatch)
    with pytest.raises(named_pipe_client.HostControlClientError, match="legacy_worker_id_lifecycle_disabled"):
        client.stop_worker("worker-a")
    assert "request" not in captured

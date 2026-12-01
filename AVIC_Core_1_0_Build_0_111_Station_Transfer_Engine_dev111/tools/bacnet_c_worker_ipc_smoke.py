#!/usr/bin/env python3
"""IPC lifecycle smoke test for the native AVIC BACnet/IP C Worker."""
from __future__ import annotations

import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
from uuid import uuid4
from datetime import datetime, timezone


def read_exact(stream, size: int) -> bytes:
    data = bytearray()
    while len(data) < size:
        chunk = stream.read(size - len(data))
        if not chunk:
            raise RuntimeError("BACnet C Worker closed IPC stdout unexpectedly")
        data.extend(chunk)
    return bytes(data)


def utc_now() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


def exchange(process: subprocess.Popen[bytes], scope: dict, sequence: int,
             kind: str, payload: dict, message_id: str | None = None) -> dict:
    assert process.stdin is not None and process.stdout is not None
    message_id = message_id or str(uuid4())
    frame = {
        "contract": "avic.driver.ipc", "version": 1,
        "message_id": message_id, "kind": kind, "sequence": sequence,
        "sent_at": utc_now(), "correlation_id": None, **scope, "payload": payload,
    }
    body = json.dumps(frame, separators=(",", ":")).encode("utf-8")
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    length = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    if not 0 < length <= 1024 * 1024:
        raise RuntimeError(f"invalid IPC response length: {length}")
    response = json.loads(read_exact(process.stdout, length))
    required = {
        "contract", "version", "message_id", "kind", "installation_id",
        "project_id", "station_id", "driver_instance_id", "worker_id",
        "generation", "sequence", "sent_at", "correlation_id", "payload",
    }
    if set(response) != required:
        raise RuntimeError(f"BACnet response does not use exact shared IPC v1 fields: {response!r}")
    if response.get("correlation_id") != message_id:
        raise RuntimeError("IPC correlation_id mismatch")
    if response.get("sequence") != sequence:
        raise RuntimeError("IPC response sequence mismatch")
    if response.get("worker_id") != scope["worker_id"]:
        raise RuntimeError("IPC worker identity mismatch")
    return response


def ready_handshake(executable: Path, scope: dict, env: dict) -> None:
    process = subprocess.Popen(
        [str(executable)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0, shell=False, env=env,
    )
    try:
        response = exchange(process, scope, 1, "initialize", {"handshake_version": 1, "driver_id": "bacnet-ip"})
        assert response["kind"] == "ready"
        assert response["payload"] == {
            "driver_id": "bacnet-ip",
            "package_version": "0.1.0",
            "ipc_contract_version": "1.0",
            "capabilities": ["point.read", "diagnostics.read"],
        }
        heartbeat_id = str(uuid4())
        heartbeat_ack = exchange(
            process, scope, 2, "heartbeat",
            {"heartbeat_version": 1, "nonce": "bacnet-heartbeat-1"},
            message_id=heartbeat_id,
        )
        assert heartbeat_ack["kind"] == "heartbeat_ack"
        assert heartbeat_ack["correlation_id"] == heartbeat_id
        assert heartbeat_ack["payload"] == {
            "heartbeat_version": 1, "nonce": "bacnet-heartbeat-1",
        }
        invalid_heartbeat = exchange(
            process, scope, 3, "heartbeat",
            {"heartbeat_version": 1, "nonce": "not a valid nonce"},
        )
        assert invalid_heartbeat["kind"] == "error"
        assert invalid_heartbeat["payload"]["code"] == "INVALID_HEARTBEAT"
        invalid_stop = exchange(process, scope, 4, "stop", {
            "stop_version": 1, "lifecycle_attempt_id": str(uuid4()), "unexpected": True,
        })
        assert invalid_stop["kind"] == "error"
        assert invalid_stop["payload"]["code"] == "INVALID_STOP"
        attempt = str(uuid4())
        stopped = exchange(process, scope, 5, "stop", {
            "stop_version": 1, "lifecycle_attempt_id": attempt,
        })
        assert stopped["kind"] == "stop_ack"
        assert stopped["payload"] == {"stop_version": 1, "lifecycle_attempt_id": attempt}
        process.stdin.close()
        if process.wait(timeout=5) != 0:
            stderr = process.stderr.read().decode("utf-8", errors="replace") if process.stderr else ""
            raise RuntimeError(f"READY Worker exited unexpectedly: {stderr[-2000:]}")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: bacnet_c_worker_ipc_smoke.py WORKER")
    executable = Path(sys.argv[1]).resolve()
    if not executable.is_file():
        raise SystemExit(f"worker executable not found: {executable}")
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind(("127.0.0.1", 0))
        local_port = sock.getsockname()[1]

    scope = {
        "installation_id": "install-bacnet-smoke",
        "project_id": "project-bacnet-smoke",
        "station_id": "station-bacnet-smoke",
        "driver_instance_id": "driver-bacnet-smoke",
        "worker_id": str(uuid4()), "generation": 1,
    }
    env = {
        key: value for key, value in os.environ.items()
        if key.upper() in {"PATH", "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "TMPDIR", "LANG", "LC_ALL"}
    }
    process = subprocess.Popen(
        [str(executable)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0, shell=False, env=env,
    )
    try:
        r = exchange(process, scope, 1, "initialize", {})
        assert r["kind"] == "initialized" and r["payload"]["version"] == 1

        r = exchange(process, scope, 2, "configure", {
            "protocol": "bacnet-ip", "host": "127.0.0.1", "port": local_port,
            "local_port": local_port, "device_instance": 123456, "timeout_ms": 1000, "api_token": "must-be-rejected",
        })
        assert r["kind"] == "error" and r["payload"]["code"] == "INVALID_CONFIGURATION"

        r = exchange(process, scope, 3, "configure", {
            "protocol": "bacnet-ip", "host": "999999999999999999999.0.0.1", "port": local_port,
            "local_port": local_port, "device_instance": 123456, "timeout_ms": 1000,
        })
        assert r["kind"] == "error" and r["payload"]["code"] == "INVALID_CONFIGURATION"

        r = exchange(process, scope, 4, "configure", {
            "protocol": "bacnet-ip", "host": "127.0.0.1", "port": local_port,
            "local_port": local_port, "device_instance": 123456, "timeout_ms": 1000,
        })
        assert r["kind"] == "configured"

        r = exchange(process, scope, 5, "start", {})
        assert r["kind"] == "status" and r["payload"]["state"] == "RUNNING"
        r = exchange(process, scope, 6, "get_status", {})
        assert r["kind"] == "status" and r["payload"]["write_supported"] is False
        r = exchange(process, scope, 7, "write", {})
        assert r["kind"] == "error" and r["payload"]["code"] == "WRITE_DISABLED"
        invalid_stop = exchange(process, scope, 8, "stop", {
            "stop_version": 1, "lifecycle_attempt_id": str(uuid4()), "unexpected": True,
        })
        assert invalid_stop["kind"] == "error"
        assert invalid_stop["payload"]["code"] == "INVALID_STOP"
        attempt = str(uuid4())
        r = exchange(process, scope, 9, "stop", {
            "stop_version": 1, "lifecycle_attempt_id": attempt,
        })
        assert r["kind"] == "stop_ack"
        assert r["payload"] == {"stop_version": 1, "lifecycle_attempt_id": attempt}
        process.stdin.close()
        code = process.wait(timeout=5)
        if code != 0:
            stderr = process.stderr.read().decode("utf-8", errors="replace") if process.stderr else ""
            raise RuntimeError(f"worker exited with {code}: {stderr[-2000:]}")
        ready_handshake(executable, scope, env)
        print("bacnet_c_worker_ipc_smoke=passed lifecycle=legacy+READY/configure/start/status/correlated-stop-ack secret_rejected=1 invalid_ipv4_rejected=1 write_disabled=1")
        return 0
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)


if __name__ == "__main__":
    raise SystemExit(main())

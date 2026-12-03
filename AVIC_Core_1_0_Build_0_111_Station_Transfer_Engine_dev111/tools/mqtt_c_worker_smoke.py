#!/usr/bin/env python3
from __future__ import annotations

import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import uuid


MAX_FRAME = 1024 * 1024


def read_exact(stream, size: int) -> bytes:
    data = bytearray()
    while len(data) < size:
        chunk = stream.read(size - len(data))
        if not chunk:
            raise RuntimeError("MQTT C Worker closed stdout during a framed response")
        data.extend(chunk)
    return bytes(data)


def encode(scope: dict, sequence: int, kind: str, payload: dict, message_id: str | None = None) -> tuple[bytes, str]:
    message_id = message_id or str(uuid.uuid4())
    frame = {
        "contract": "avic.driver.ipc",
        "version": 1,
        "message_id": message_id,
        "kind": kind,
        "sequence": sequence,
        **scope,
        "payload": payload,
    }
    body = json.dumps(frame, separators=(",", ":"), ensure_ascii=True).encode("utf-8")
    return struct.pack(">I", len(body)) + body, message_id


def write_frame(process: subprocess.Popen, scope: dict, sequence: int, kind: str, payload: dict) -> str:
    assert process.stdin is not None
    data, message_id = encode(scope, sequence, kind, payload)
    process.stdin.write(data)
    process.stdin.flush()
    return message_id


def read_frame(process: subprocess.Popen) -> dict:
    assert process.stdout is not None
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    if not 0 < size <= MAX_FRAME:
        raise RuntimeError(f"invalid MQTT Worker IPC response size: {size}")
    return json.loads(read_exact(process.stdout, size))


def exchange(process: subprocess.Popen, scope: dict, sequence: int, kind: str, payload: dict) -> dict:
    message_id = write_frame(process, scope, sequence, kind, payload)
    response = read_frame(process)
    if response.get("correlation_id") != message_id:
        raise RuntimeError(f"{kind}: correlation_id mismatch: {response!r}")
    if response.get("worker_id") != scope["worker_id"] or response.get("generation") != scope["generation"]:
        raise RuntimeError(f"{kind}: worker scope mismatch: {response!r}")
    return response


def new_scope() -> dict:
    return {
        "installation_id": "ci-installation",
        "project_id": "ci-project",
        "station_id": "ci-station",
        "driver_instance_id": "ci-mqtt-driver",
        "worker_id": str(uuid.uuid4()),
        "generation": 1,
    }


def start_worker(executable: str) -> tuple[subprocess.Popen, dict]:
    env = {
        key: value for key, value in os.environ.items()
        if key.upper() in {"PATH", "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "TMPDIR", "LANG", "LC_ALL"}
    }
    process = subprocess.Popen(
        [executable],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        bufsize=0,
        shell=False,
        env=env,
    )
    scope = new_scope()
    ready = exchange(process, scope, 1, "initialize", {"handshake_version": 1, "driver_id": "mqtt"})
    if ready.get("kind") != "ready":
        raise RuntimeError(f"MQTT READY handshake failed: {ready!r}")
    if ready.get("payload", {}).get("capabilities") != ["point.read", "telemetry.subscribe", "diagnostics.read"]:
        raise RuntimeError(f"unexpected MQTT capabilities: {ready!r}")
    return process, scope


def stop_v1(process: subprocess.Popen, scope: dict, sequence: int) -> None:
    attempt = str(uuid.uuid4())
    response = exchange(process, scope, sequence, "stop", {
        "stop_version": 1,
        "lifecycle_attempt_id": attempt,
    })
    if response.get("kind") != "stop_ack":
        raise RuntimeError(f"STOP v1 did not return stop_ack: {response!r}")
    if response.get("payload") != {"stop_version": 1, "lifecycle_attempt_id": attempt}:
        raise RuntimeError(f"STOP v1 payload mismatch: {response!r}")
    assert process.stdin is not None
    process.stdin.close()
    code = process.wait(timeout=5)
    if code != 0:
        stderr = process.stderr.read().decode("utf-8", errors="replace") if process.stderr else ""
        raise RuntimeError(f"MQTT Worker did not exit cleanly after STOP v1/EOF: {code}: {stderr[-2000:]}")


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: mqtt_c_worker_smoke.py PATH_TO_MQTT_C_WORKER")
    executable = str(Path(sys.argv[1]).resolve())
    if not Path(executable).is_file():
        raise SystemExit(f"MQTT C Worker executable not found: {executable}")

    with tempfile.NamedTemporaryFile(prefix="avic-mqtt-ca-", suffix=".pem", delete=False) as ca_file:
        ca_path = ca_file.name
    try:
        process, scope = start_worker(executable)
        heartbeat = exchange(process, scope, 2, "heartbeat", {
            "heartbeat_version": 1,
            "nonce": "mqtt-ci-heartbeat",
        })
        if heartbeat.get("kind") != "heartbeat_ack":
            raise RuntimeError(f"MQTT heartbeat failed: {heartbeat!r}")

        invalid_heartbeat = exchange(process, scope, 3, "heartbeat", {
            "heartbeat_version": 1,
            "nonce": "invalid nonce with spaces",
        })
        if invalid_heartbeat.get("kind") != "error" or invalid_heartbeat.get("payload", {}).get("code") != "INVALID_HEARTBEAT":
            raise RuntimeError(f"invalid heartbeat was not rejected: {invalid_heartbeat!r}")

        secret_config = {
            "host": "127.0.0.1",
            "client_id": "avic-mqtt-ci",
            "port": 8883,
            "keepalive": 30,
            "mqtt_version": "3.1.1",
            "tls_ca_file": ca_path,
            "bindings": [{"point_id": "p1", "topic": "site/ahu/temperature", "qos": 1, "decoder": "json-number"}],
            "password": "must-not-be-accepted",
        }
        rejected_secret = exchange(process, scope, 4, "configure", secret_config)
        if rejected_secret.get("kind") != "error" or rejected_secret.get("payload", {}).get("code") != "INVALID_CONFIGURATION":
            raise RuntimeError(f"secret-bearing configuration was not rejected: {rejected_secret!r}")

        valid_config = {key: value for key, value in secret_config.items() if key != "password"}
        if os.name == "nt":
            data_plane = {
                "endpoint": r"\\.\pipe\avic-worker-mqtt-ci",
                "expected_server_pid": os.getpid(),
                "connect_timeout_ms": 1000,
                "io_timeout_ms": 1000,
                "worker_id": scope["worker_id"],
                "generation": scope["generation"],
                "runtime_generation": 1,
                "epoch": 1,
                "session_id": "ci-mqtt-session",
                "expected_server_sid": "S-1-5-18",
            }
        else:
            data_plane = {
                "endpoint": "/run/avic/station/mqtt-ci.sock",
                "expected_server_pid": os.getpid(),
                "connect_timeout_ms": 1000,
                "io_timeout_ms": 1000,
                "worker_id": scope["worker_id"],
                "generation": scope["generation"],
                "runtime_generation": 1,
                "epoch": 1,
                "session_id": "ci-mqtt-session",
                "expected_server_uid": os.getuid(),
                "expected_server_gid": os.getgid(),
            }
        valid_config["data_plane"] = data_plane
        invalid_host_config = dict(valid_config)
        invalid_host_config["host"] = "broker.example/path"
        invalid_host = exchange(process, scope, 5, "configure", invalid_host_config)
        if invalid_host.get("kind") != "error" or invalid_host.get("payload", {}).get("code") != "INVALID_CONFIGURATION":
            raise RuntimeError(f"MQTT broker URI injection was not rejected: {invalid_host!r}")

        configured = exchange(process, scope, 6, "configure", valid_config)
        if configured.get("kind") != "configured" or configured.get("payload", {}).get("write_supported") is not False:
            raise RuntimeError(f"valid read-only MQTT configuration failed: {configured!r}")

        write_rejected = exchange(process, scope, 7, "publish", {"topic": "site/command", "payload": "1"})
        if write_rejected.get("kind") != "error" or write_rejected.get("payload", {}).get("code") != "WRITE_DISABLED":
            raise RuntimeError(f"MQTT publish/write bypass was not rejected: {write_rejected!r}")

        invalid_stop = exchange(process, scope, 8, "stop", {
            "stop_version": 1,
            "lifecycle_attempt_id": str(uuid.uuid4()),
            "unexpected": True,
        })
        if invalid_stop.get("kind") != "error" or invalid_stop.get("payload", {}).get("code") != "INVALID_STOP":
            raise RuntimeError(f"non-exact STOP v1 payload was not rejected: {invalid_stop!r}")

        stop_v1(process, scope, 9)

        # A second process proves that bytes after STOP ACK are rejected rather than
        # interpreted as another lifecycle command.
        process2, scope2 = start_worker(executable)
        assert process2.stdin is not None
        attempt2 = str(uuid.uuid4())
        stop_frame, stop_id = encode(scope2, 2, "stop", {
            "stop_version": 1,
            "lifecycle_attempt_id": attempt2,
        })
        trailing_frame, _ = encode(scope2, 3, "heartbeat", {
            "heartbeat_version": 1,
            "nonce": "must-not-run",
        })
        process2.stdin.write(stop_frame + trailing_frame)
        process2.stdin.flush()
        ack = read_frame(process2)
        if ack.get("kind") != "stop_ack" or ack.get("correlation_id") != stop_id:
            raise RuntimeError(f"STOP ACK missing before trailing-data rejection: {ack!r}")
        code2 = process2.wait(timeout=5)
        if code2 != 2:
            stderr = process2.stderr.read().decode("utf-8", errors="replace") if process2.stderr else ""
            raise RuntimeError(f"trailing IPC after STOP ACK was not rejected (exit={code2}): {stderr[-2000:]}")
        process2.stdin.close()

        print("mqtt_c_worker_ipc_smoke=passed READY/heartbeat/configure/secret_rejection/read_only/STOP-v1-ACK/EOF/trailing-frame-fence")
        return 0
    finally:
        try:
            os.unlink(ca_path)
        except OSError:
            pass


if __name__ == "__main__":
    raise SystemExit(main())

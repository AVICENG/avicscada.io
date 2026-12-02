#!/usr/bin/env python3
"""Fail-closed negative IPC acceptance for the native BACnet C Worker."""
from __future__ import annotations

import json
from pathlib import Path
import struct
import subprocess
import sys
from uuid import uuid4


MAX_FRAME = 1024 * 1024


def read_exact(stream, size: int) -> bytes:
    data = bytearray()
    while len(data) < size:
        chunk = stream.read(size - len(data))
        if not chunk:
            raise RuntimeError("worker closed IPC stream during handshake")
        data.extend(chunk)
    return bytes(data)


def send(process: subprocess.Popen[bytes], frame: dict) -> None:
    assert process.stdin is not None
    body = json.dumps(frame, separators=(",", ":")).encode("utf-8")
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()


def handshake(process: subprocess.Popen[bytes], scope: dict) -> None:
    send(process, {
        "contract": "avic.driver.ipc", "version": 1, "message_id": str(uuid4()),
        "kind": "initialize", "sequence": 1, **scope, "payload": {},
    })
    assert process.stdout is not None
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    response = json.loads(read_exact(process.stdout, size))
    assert response["kind"] == "initialized"
    assert response["sequence"] == 1


def receive(process: subprocess.Popen[bytes]) -> dict:
    assert process.stdout is not None
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    return json.loads(read_exact(process.stdout, size))


def expect_stop_v1(executable: Path) -> None:
    scope = {
        "installation_id": "install-stop-test",
        "project_id": "project-stop-test",
        "station_id": "station-stop-test",
        "driver_instance_id": "driver-stop-test",
        "worker_id": str(uuid4()), "generation": 11,
    }
    process = subprocess.Popen(
        [str(executable)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0, shell=False,
    )
    try:
        handshake(process, scope)
        legacy_id = str(uuid4())
        send(process, {
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": legacy_id, "kind": "shutdown", "sequence": 2,
            **scope, "payload": {},
        })
        legacy = receive(process)
        assert legacy["kind"] == "error"
        assert legacy["correlation_id"] == legacy_id
        assert legacy["payload"]["code"] == "STOP_ACK_REQUIRED"
        assert process.poll() is None, "Legacy shutdown must not terminate the Worker"

        invalid_id = str(uuid4())
        send(process, {
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": invalid_id, "kind": "stop", "sequence": 3,
            **scope, "payload": {"stop_version": 1},
        })
        invalid = receive(process)
        assert invalid["kind"] == "error"
        assert invalid["payload"]["code"] == "INVALID_STOP"

        stop_id = str(uuid4())
        attempt_id = str(uuid4())
        send(process, {
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": stop_id, "kind": "stop", "sequence": 4,
            **scope, "payload": {
                "stop_version": 1,
                "lifecycle_attempt_id": attempt_id,
            },
        })
        ack = receive(process)
        assert ack["kind"] == "stop_ack"
        assert ack["correlation_id"] == stop_id
        assert ack["payload"] == {
            "stop_version": 1,
            "lifecycle_attempt_id": attempt_id,
        }
        assert process.poll() is None, "Worker must wait for Supervisor stdin EOF after ACK"
        assert process.stdin is not None
        process.stdin.close()
        assert process.wait(timeout=5) == 0
        print("stop_v1=passed invalid_rejected exact_ack_correlated eof_exit=passed")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)


def expect_rejected(executable: Path, attack: str) -> None:
    scope = {
        "installation_id": "install-negative-test",
        "project_id": "project-negative-test",
        "station_id": "station-negative-test",
        "driver_instance_id": "driver-negative-test",
        "worker_id": str(uuid4()), "generation": 7,
    }
    process = subprocess.Popen(
        [str(executable)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0, shell=False,
    )
    try:
        handshake(process, scope)
        assert process.stdin is not None
        if attack == "oversized_frame":
            process.stdin.write(struct.pack(">I", MAX_FRAME + 1))
            process.stdin.flush()
        elif attack == "invalid_json":
            process.stdin.write(struct.pack(">I", 1) + b"{")
            process.stdin.flush()
        elif attack == "duplicate_json_key":
            body = b'{"contract":"avic.driver.ipc","contract":"evil"}'
            process.stdin.write(struct.pack(">I", len(body)) + body)
            process.stdin.flush()
        else:
            frame = {
                "contract": "avic.driver.ipc", "version": 1,
                "message_id": str(uuid4()), "kind": "get_status",
                "sequence": 2, **scope, "payload": {},
            }
            if attack == "wrong_worker_id":
                frame["worker_id"] = str(uuid4())
            elif attack == "wrong_installation":
                frame["installation_id"] = "foreign-installation"
            elif attack == "wrong_project":
                frame["project_id"] = "foreign-project"
            elif attack == "wrong_station":
                frame["station_id"] = "foreign-station"
            elif attack == "wrong_driver":
                frame["driver_instance_id"] = "foreign-driver"
            elif attack == "stale_generation":
                frame["generation"] = 6
            elif attack == "replayed_sequence":
                frame["sequence"] = 1
            elif attack == "invalid_message_uuid":
                frame["message_id"] = "not-a-uuid"
            else:
                raise AssertionError(f"unknown attack: {attack}")
            send(process, frame)
        process.stdin.close()
        code = process.wait(timeout=5)
        if code == 0:
            raise AssertionError(f"worker accepted hostile IPC case: {attack}")
        print(f"rejected={attack} exit={code}")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)



def expect_config_schema_rejected(executable: Path, payload: dict, label: str) -> None:
    scope = {
        "installation_id": "install-config-test",
        "project_id": "project-config-test",
        "station_id": "station-config-test",
        "driver_instance_id": "driver-config-test",
        "worker_id": str(uuid4()), "generation": 13,
    }
    process = subprocess.Popen(
        [str(executable)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0, shell=False,
    )
    try:
        handshake(process, scope)
        message_id = str(uuid4())
        send(process, {
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": message_id, "kind": "configure", "sequence": 2,
            **scope, "payload": payload,
        })
        response = receive(process)
        assert response["kind"] == "error", (label, response)
        assert response["correlation_id"] == message_id
        assert response["payload"]["code"] == "INVALID_CONFIGURATION"
        process.stdin.close()
        assert process.wait(timeout=5) == 0
        print(f"config_rejected={label}")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)


def expect_strict_config_schema(executable: Path) -> None:
    base = {
        "protocol": "bacnet-ip", "host": "127.0.0.1",
        "port": 47808, "local_port": 47808,
        "device_instance": 1234, "timeout_ms": 1000,
    }
    unknown = dict(base, unreviewed_option=True)
    expect_config_schema_rejected(executable, unknown, "unknown_field")
    wrong_type = dict(base, timeout_ms="1000")
    expect_config_schema_rejected(executable, wrong_type, "timeout_wrong_type")


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: bacnet_c_worker_ipc_negative_acceptance.py WORKER")
    executable = Path(sys.argv[1]).resolve()
    if not executable.is_file():
        raise SystemExit(f"worker executable not found: {executable}")
    attacks = (
        "wrong_worker_id", "wrong_installation", "wrong_project",
        "wrong_station", "wrong_driver", "stale_generation",
        "replayed_sequence", "invalid_message_uuid", "oversized_frame",
        "invalid_json", "duplicate_json_key",
    )
    for attack in attacks:
        expect_rejected(executable, attack)
    expect_strict_config_schema(executable)
    expect_stop_v1(executable)
    print(f"bacnet_c_worker_ipc_negative_acceptance=passed cases={len(attacks)} strict_config=passed stop_v1=passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

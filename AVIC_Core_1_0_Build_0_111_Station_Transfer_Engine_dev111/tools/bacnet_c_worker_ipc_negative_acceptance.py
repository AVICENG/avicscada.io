#!/usr/bin/env python3
"""Fail-closed negative IPC acceptance for the native BACnet C Worker."""
from __future__ import annotations

import json
from pathlib import Path
import struct
import subprocess
import sys
from datetime import datetime, timezone
from uuid import uuid4


MAX_FRAME = 1024 * 1024


def utc_now() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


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
        "kind": "initialize", "sequence": 1, **scope,
        "sent_at": utc_now(), "correlation_id": None, "payload": {},
    })
    assert process.stdout is not None
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    response = json.loads(read_exact(process.stdout, size))
    assert response["kind"] == "initialized"
    assert response["sequence"] == 1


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
                "sequence": 2, **scope, "sent_at": utc_now(),
                "correlation_id": None, "payload": {},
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
            elif attack == "extra_top_level_field":
                frame["epoch"] = 1
            elif attack == "missing_sent_at":
                frame.pop("sent_at")
            elif attack == "non_null_request_correlation":
                frame["correlation_id"] = str(uuid4())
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


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: bacnet_c_worker_ipc_negative_acceptance.py WORKER")
    executable = Path(sys.argv[1]).resolve()
    if not executable.is_file():
        raise SystemExit(f"worker executable not found: {executable}")
    attacks = (
        "wrong_worker_id", "wrong_installation", "wrong_project",
        "wrong_station", "wrong_driver", "stale_generation",
        "replayed_sequence", "invalid_message_uuid", "extra_top_level_field",
        "missing_sent_at", "non_null_request_correlation", "oversized_frame",
        "invalid_json", "duplicate_json_key",
    )
    for attack in attacks:
        expect_rejected(executable, attack)
    print(f"bacnet_c_worker_ipc_negative_acceptance=passed cases={len(attacks)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Cross-protocol acceptance for the shared C Worker STOP v1 contract."""
from __future__ import annotations

from datetime import datetime, timedelta, timezone
import json
import struct
import subprocess
import sys
import uuid

MAX_FRAME = 1024 * 1024
DRIVER_IDS = {
    "modbus": "modbus-tcp",
    "bacnet": "bacnet-ip",
    "knx": "knxnet-ip",
    "mqtt": "mqtt",
    "snmp": "snmp",
}


def request_timestamp() -> str:
    # Keep the request timestamp older than the response by a deterministic
    # margin; millisecond clocks can legitimately return the same instant.
    return (datetime.now(timezone.utc) - timedelta(seconds=2)).isoformat(
        timespec="milliseconds"
    ).replace("+00:00", "Z")


def read_exact(stream, size: int) -> bytes:
    data = bytearray()
    while len(data) < size:
        chunk = stream.read(size - len(data))
        if not chunk:
            raise RuntimeError("C Worker closed stdout before complete IPC response")
        data.extend(chunk)
    return bytes(data)


def new_scope() -> dict:
    return {
        "installation_id": "ci-stop-installation",
        "project_id": "ci-stop-project",
        "station_id": "ci-stop-station",
        "driver_instance_id": "ci-stop-driver",
        "worker_id": str(uuid.uuid4()),
        "generation": 1,
    }


def make_request(scope: dict, sequence: int, kind: str, payload: dict) -> dict:
    return {
        "contract": "avic.driver.ipc",
        "version": 1,
        "message_id": str(uuid.uuid4()),
        "kind": kind,
        **scope,
        "sequence": sequence,
        "sent_at": request_timestamp(),
        "correlation_id": None,
        "payload": payload,
    }


def exchange(process: subprocess.Popen, scope: dict, sequence: int,
             kind: str, payload: dict) -> dict:
    request = make_request(scope, sequence, kind, payload)
    body = json.dumps(request, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    if not 0 < size <= MAX_FRAME:
        raise RuntimeError(f"invalid response frame length: {size}")
    response = json.loads(read_exact(process.stdout, size))
    expected_fields = {
        "contract", "version", "message_id", "kind", "installation_id",
        "project_id", "station_id", "driver_instance_id", "worker_id",
        "generation", "sequence", "sent_at", "correlation_id", "payload",
    }
    if set(response) != expected_fields:
        raise RuntimeError(f"response does not match shared IPC v1 envelope: {response!r}")
    if response["contract"] != "avic.driver.ipc" or response["version"] != 1:
        raise RuntimeError("response contract/version mismatch")
    if response["correlation_id"] != request["message_id"]:
        raise RuntimeError("response correlation_id does not match request message_id")
    for field, expected in scope.items():
        if response.get(field) != expected:
            raise RuntimeError(f"response Worker scope mismatch: {field}")
    try:
        uuid.UUID(response["message_id"])
        sent_at = datetime.fromisoformat(response["sent_at"].replace("Z", "+00:00"))
    except (ValueError, TypeError, KeyError) as exc:
        raise RuntimeError("response message_id/sent_at is invalid") from exc
    if sent_at.utcoffset() != timezone.utc.utcoffset(sent_at):
        raise RuntimeError("response timestamp is not UTC")
    if response["sent_at"] == request["sent_at"]:
        raise RuntimeError("response reused request sent_at instead of stamping its own response")
    if response["sequence"] != sequence:
        raise RuntimeError(f"response sequence mismatch: expected {sequence}, got {response['sequence']}")
    return response


def initialize(process: subprocess.Popen, scope: dict, driver: str) -> None:
    payload = {"handshake_version": 1, "driver_id": DRIVER_IDS[driver]}
    if driver == "knx":
        payload["trusted_binding"] = {
            "artifact_id": "ci-stop-artifact",
            "session_id": str(uuid.uuid4()),
            "epoch": 1,
            "control_revision": 1,
        }
    ready = exchange(process, scope, 1, "initialize", payload)
    if ready["kind"] != "ready":
        raise RuntimeError(f"{driver} Worker did not complete Supervisor READY v1: {ready!r}")


def valid_stop(executable: str, driver: str) -> None:
    scope = new_scope()
    process = subprocess.Popen(
        [executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    try:
        initialize(process, scope, driver)
        legacy = exchange(process, scope, 2, "shutdown", {})
        if legacy["kind"] != "error" or legacy["payload"].get("code") != "STOP_ACK_REQUIRED":
            raise RuntimeError(f"{driver} Worker accepted legacy shutdown path: {legacy!r}")
        attempt = str(uuid.uuid4())
        ack = exchange(process, scope, 3, "stop", {
            "stop_version": 1,
            "lifecycle_attempt_id": attempt,
        })
        if ack["kind"] != "stop_ack" or ack["payload"] != {
            "stop_version": 1,
            "lifecycle_attempt_id": attempt,
        }:
            raise RuntimeError(f"{driver} Worker STOP_ACK does not match exact lifecycle attempt: {ack!r}")
        process.stdin.close()
        code = process.wait(timeout=5)
        if code != 0:
            detail = process.stderr.read().decode(errors="replace") if process.stderr else ""
            raise RuntimeError(f"{driver} Worker did not exit after STOP_ACK (exit={code}): {detail[-1000:]}")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        for stream in (process.stdin, process.stdout, process.stderr):
            if stream is not None and not stream.closed:
                stream.close()


def invalid_stop(executable: str, driver: str, payload: dict) -> None:
    scope = new_scope()
    process = subprocess.Popen(
        [executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    try:
        initialize(process, scope, driver)
        request = make_request(scope, 2, "stop", payload)
        body = json.dumps(request, separators=(",", ":")).encode()
        process.stdin.write(struct.pack(">I", len(body)) + body)
        process.stdin.close()
        code = process.wait(timeout=5)
        if code != 3:
            raise RuntimeError(f"{driver} Worker accepted malformed STOP payload {payload!r}; exit={code}")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        for stream in (process.stdin, process.stdout, process.stderr):
            if stream is not None and not stream.closed:
                stream.close()


def invalid_envelope(executable: str, driver: str, mutation: str) -> None:
    scope = new_scope()
    process = subprocess.Popen(
        [executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    try:
        initialize(process, scope, driver)
        request = make_request(scope, 2, "heartbeat", {"nonce": "bad-envelope"})
        if mutation == "extra_field":
            request["epoch"] = 1
        elif mutation == "missing_sent_at":
            request.pop("sent_at")
        elif mutation == "request_correlation":
            request["correlation_id"] = str(uuid.uuid4())
        else:
            raise AssertionError(f"unknown envelope mutation: {mutation}")
        body = json.dumps(request, separators=(",", ":")).encode()
        process.stdin.write(struct.pack(">I", len(body)) + body)
        process.stdin.close()
        code = process.wait(timeout=5)
        if code != 3:
            raise RuntimeError(f"{driver} Worker accepted malformed IPC v1 envelope ({mutation}); exit={code}")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        for stream in (process.stdin, process.stdout, process.stderr):
            if stream is not None and not stream.closed:
                stream.close()


def main() -> int:
    if len(sys.argv) != 3 or sys.argv[2] not in DRIVER_IDS:
        raise SystemExit("usage: worker_stop_ack_smoke.py PATH_TO_WORKER modbus|bacnet|knx|mqtt|snmp")
    executable, driver = sys.argv[1], sys.argv[2]
    valid_stop(executable, driver)
    invalid_stop(executable, driver, {
        "stop_version": 2, "lifecycle_attempt_id": str(uuid.uuid4()),
    })
    invalid_stop(executable, driver, {
        "stop_version": 1, "lifecycle_attempt_id": "not-a-uuid",
    })
    invalid_stop(executable, driver, {"stop_version": 1})
    for mutation in ("extra_field", "missing_sent_at", "request_correlation"):
        invalid_envelope(executable, driver, mutation)
    print(f"{driver} C Worker exact IPC v1 / correlated STOP_ACK / shutdown rejection / malformed envelope and STOP negatives passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
from __future__ import annotations
import json
import struct
import subprocess
import sys
import uuid
from datetime import datetime, timezone

MAX_FRAME = 1024 * 1024

def read_exact(stream, size):
    result = bytearray()
    while len(result) < size:
        part = stream.read(size - len(result))
        if not part:
            raise RuntimeError("SNMP Worker closed stdout during IPC frame")
        result.extend(part)
    return bytes(result)

def utc_now():
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")

def new_scope():
    return {
        "installation_id": "ci-installation",
        "project_id": "ci-project",
        "station_id": "ci-station",
        "driver_instance_id": "ci-snmp-driver",
        "worker_id": str(uuid.uuid4()),
        "generation": 1,
    }

def request(scope, sequence, kind, payload):
    return {
        "contract": "avic.driver.ipc",
        "version": 1,
        "message_id": str(uuid.uuid4()),
        "kind": kind,
        **scope,
        "sequence": sequence,
        "sent_at": utc_now(),
        "correlation_id": None,
        "payload": payload,
    }

def exchange(process, scope, sequence, kind, payload):
    message = request(scope, sequence, kind, payload)
    body = json.dumps(message, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    if not 0 < size <= MAX_FRAME:
        raise RuntimeError("invalid SNMP Worker IPC frame")
    response = json.loads(read_exact(process.stdout, size))
    required = {
        "contract", "version", "message_id", "kind", "installation_id",
        "project_id", "station_id", "driver_instance_id", "worker_id",
        "generation", "sequence", "sent_at", "correlation_id", "payload",
    }
    if set(response) != required:
        raise RuntimeError(f"response is not exact avic.driver.ipc v1: {response!r}")
    if response["contract"] != "avic.driver.ipc" or response["version"] != 1:
        raise RuntimeError("response contract/version mismatch")
    if response["correlation_id"] != message["message_id"]:
        raise RuntimeError("response correlation_id does not match request message_id")
    if not isinstance(response["message_id"], str) or not isinstance(response["sequence"], int):
        raise RuntimeError("response message_id/sequence invalid")
    if response["sent_at"][-1:] != "Z":
        raise RuntimeError("response sent_at is not UTC")
    return message, response

def start(executable, scope):
    process = subprocess.Popen(
        [executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    _, ready = exchange(process, scope, 1, "initialize",
        {"handshake_version": 1, "driver_id": "snmp"})
    if ready["kind"] != "ready":
        raise RuntimeError(f"READY failed: {ready!r}")
    _, configured = exchange(process, scope, 2, "configure",
        {"remote_host": "192.0.2.10", "credential_profile": "secretstore://snmp/site-a"})
    if configured["kind"] != "configured":
        raise RuntimeError(f"configure failed: {configured!r}")
    return process

def verify_fence(executable, field, stale_value):
    scope = new_scope()
    process = start(executable, scope)
    stale = dict(scope)
    stale[field] = stale_value
    message = request(stale, 3, "heartbeat", {"nonce": "stale"})
    body = json.dumps(message, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    process.stdin.close()
    code = process.wait(timeout=5)
    if process.stdout:
        process.stdout.close()
    if process.stderr:
        process.stderr.close()
    if code != 3:
        raise RuntimeError(f"stale {field} was not fenced; Worker exit={code}")

def verify_invalid_stop(executable, payload, expected_exit=3):
    scope = new_scope()
    process = start(executable, scope)
    message = request(scope, 3, "stop", payload)
    body = json.dumps(message, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.close()
    code = process.wait(timeout=5)
    if process.stdout:
        process.stdout.close()
    if process.stderr:
        process.stderr.close()
    if code != expected_exit:
        raise RuntimeError(f"invalid STOP payload was not rejected: {payload!r}; exit={code}")

def verify_replay(executable):
    scope = new_scope()
    process = start(executable, scope)
    message = request(scope, 2, "heartbeat", {"nonce": "replayed-sequence"})
    body = json.dumps(message, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.close()
    code = process.wait(timeout=5)
    if process.stdout:
        process.stdout.close()
    if process.stderr:
        process.stderr.close()
    if code != 3:
        raise RuntimeError(f"replayed/out-of-order sequence was not rejected; exit={code}")

def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: snmp_c_worker_smoke.py PATH_TO_WORKER")
    executable = sys.argv[1]
    scope = new_scope()
    process = start(executable, scope)
    _, heartbeat = exchange(process, scope, 3, "heartbeat", {"nonce": "ci"})
    if heartbeat["kind"] != "heartbeat_ack":
        raise RuntimeError(f"heartbeat failed: {heartbeat!r}")
    attempt = str(uuid.uuid4())
    _, ack = exchange(process, scope, 4, "stop",
        {"stop_version": 1, "lifecycle_attempt_id": attempt})
    if ack["kind"] != "stop_ack" or ack["payload"] != {
        "stop_version": 1, "lifecycle_attempt_id": attempt
    }:
        raise RuntimeError(f"STOP_ACK payload mismatch: {ack!r}")
    if process.wait(timeout=5) != 0:
        raise RuntimeError("Worker did not exit after correlated STOP_ACK")
    process.stdout.close()
    if process.stderr:
        process.stderr.close()

    verify_invalid_stop(executable, {"stop_version": 2, "lifecycle_attempt_id": str(uuid.uuid4())})
    verify_invalid_stop(executable, {"stop_version": 1, "lifecycle_attempt_id": "not-a-uuid"})
    verify_invalid_stop(executable, {"stop_version": 1})
    verify_replay(executable)
    for field, stale in [
        ("generation", 2),
        ("worker_id", str(uuid.uuid4())),
        ("driver_instance_id", "stale-driver"),
        ("station_id", "stale-station"),
        ("project_id", "stale-project"),
        ("installation_id", "stale-installation"),
    ]:
        verify_fence(executable, field, stale)
    print("SNMP C Worker exact IPC v1 envelope, response correlation, STOP_ACK and negative fencing checks passed")

if __name__ == "__main__":
    main()

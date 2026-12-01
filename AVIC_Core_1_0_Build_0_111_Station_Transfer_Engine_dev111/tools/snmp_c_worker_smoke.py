#!/usr/bin/env python3
from __future__ import annotations

import datetime
import json
import re
import struct
import subprocess
import sys
import uuid

MAX_FRAME = 1024 * 1024
IPC_FIELDS = {
    "contract", "version", "message_id", "kind",
    "installation_id", "project_id", "station_id", "driver_instance_id",
    "worker_id", "generation", "sequence", "sent_at", "correlation_id", "payload",
}


def read_exact(stream, size):
    result = bytearray()
    while len(result) < size:
        part = stream.read(size - len(result))
        if not part:
            raise RuntimeError("SNMP Worker closed stdout during IPC frame")
        result.extend(part)
    return bytes(result)


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


def validate_response(process, response, request, scope):
    if set(response) != IPC_FIELDS:
        raise RuntimeError(f"response does not use exact 14-field IPC v1 envelope: {sorted(response)}")
    if response["contract"] != "avic.driver.ipc" or response["version"] != 1:
        raise RuntimeError(f"invalid IPC response contract/version: {response!r}")
    if response["correlation_id"] != request["message_id"]:
        raise RuntimeError(f"response correlation mismatch: {response!r}")
    if not isinstance(response["message_id"], str) or not uuid.UUID(response["message_id"]):
        raise RuntimeError(f"response message_id is not a UUID: {response!r}")
    if not isinstance(response["sequence"], int) or response["sequence"] <= getattr(process, "_avic_out_sequence", 0):
        raise RuntimeError(f"response sequence is not strictly increasing: {response!r}")
    process._avic_out_sequence = response["sequence"]
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z", response["sent_at"]):
        raise RuntimeError(f"response sent_at is not UTC RFC3339: {response!r}")
    for key in ("installation_id", "project_id", "station_id", "driver_instance_id", "worker_id", "generation"):
        if response[key] != scope[key]:
            raise RuntimeError(f"response scope mismatch for {key}: {response!r}")
    if not isinstance(response["payload"], dict):
        raise RuntimeError(f"response payload is not an object: {response!r}")


def exchange(process, sequence, kind, payload, scope):
    request = {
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
    if set(request) != IPC_FIELDS:
        raise RuntimeError("smoke request does not use exact 14-field IPC v1 envelope")
    body = json.dumps(request, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    if not 0 < size <= MAX_FRAME:
        raise RuntimeError("invalid SNMP Worker IPC frame")
    response = json.loads(read_exact(process.stdout, size))
    validate_response(process, response, request, scope)
    return response


def new_scope():
    return {
        "installation_id": "ci-installation",
        "project_id": "ci-project",
        "station_id": "ci-station",
        "driver_instance_id": "ci-snmp-driver",
        "worker_id": str(uuid.uuid4()),
        "generation": 1,
    }


def start(executable, scope):
    process = subprocess.Popen(
        [executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0
    )
    ready = exchange(process, 1, "initialize", {"handshake_version": 1, "driver_id": "snmp"}, scope)
    expected_ready = {
        "driver_id": "snmp",
        "package_version": "0.1.0",
        "ipc_contract_version": "1.0",
        "capabilities": ["diagnostics.read"],
    }
    if ready.get("kind") != "ready" or ready.get("payload") != expected_ready:
        raise RuntimeError(f"READY failed or identity payload mismatch: {ready!r}")
    configured = exchange(
        process, 2, "configure",
        {"remote_host": "192.0.2.10", "credential_profile": "secretstore://snmp/site-a"},
        scope,
    )
    if configured.get("kind") != "configured":
        raise RuntimeError(f"configure failed: {configured!r}")
    return process


def verify_fence(executable, field, stale_value):
    scope = new_scope()
    process = start(executable, scope)
    stale = dict(scope)
    stale[field] = stale_value
    request = {
        "contract": "avic.driver.ipc", "version": 1,
        "message_id": str(uuid.uuid4()), "kind": "heartbeat", **stale,
        "sequence": 3, "sent_at": utc_now(), "correlation_id": None,
        "payload": {"nonce": "stale"},
    }
    body = json.dumps(request, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    process.stdin.close()
    code = process.wait(timeout=5)
    process.stdout.close()
    if process.stderr:
        process.stderr.close()
    if code != 3:
        raise RuntimeError(f"stale {field} was not fenced; Worker exit={code}")


def verify_invalid_stop(executable, payload, label):
    scope = new_scope()
    process = start(executable, scope)
    request = {
        "contract": "avic.driver.ipc", "version": 1,
        "message_id": str(uuid.uuid4()), "kind": "stop", **scope,
        "sequence": 3, "sent_at": utc_now(), "correlation_id": None,
        "payload": payload,
    }
    body = json.dumps(request, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.close()
    code = process.wait(timeout=5)
    if process.stdout:
        process.stdout.close()
    if process.stderr:
        process.stderr.close()
    if code != 3:
        raise RuntimeError(f"invalid STOP {label} was not rejected; exit={code}")

def verify_rejected_request(executable, mutate, label):
    scope = new_scope()
    process = subprocess.Popen(
        [executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0
    )
    request = {
        "contract": "avic.driver.ipc", "version": 1,
        "message_id": str(uuid.uuid4()), "kind": "initialize", **scope,
        "sequence": 1, "sent_at": utc_now(), "correlation_id": None,
        "payload": {"handshake_version": 1, "driver_id": "snmp"},
    }
    mutate(request)
    body = json.dumps(request, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    process.stdin.close()
    code = process.wait(timeout=5)
    if process.stdout:
        process.stdout.close()
    if process.stderr:
        process.stderr.close()
    if code != 3:
        raise RuntimeError(f"malformed {label} was not rejected; Worker exit={code}")


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: snmp_c_worker_smoke.py PATH_TO_WORKER")
    executable = sys.argv[1]
    scope = new_scope()
    process = start(executable, scope)
    heartbeat = exchange(process, 3, "heartbeat", {"nonce": "ci"}, scope)
    if heartbeat.get("kind") != "heartbeat_ack" or heartbeat.get("payload") != {
        "heartbeat_version": 1, "nonce": "ci"
    }:
        raise RuntimeError(f"heartbeat failed: {heartbeat!r}")

    legacy = exchange(process, 4, "shutdown", {}, scope)
    if legacy.get("kind") != "error" or legacy.get("payload", {}).get("code") != "STOP_ACK_REQUIRED":
        raise RuntimeError(f"legacy shutdown path was not rejected: {legacy!r}")

    attempt = str(uuid.uuid4())
    stopped = exchange(process, 5, "stop", {
        "stop_version": 1, "lifecycle_attempt_id": attempt
    }, scope)
    if stopped.get("kind") != "stop_ack" or stopped.get("payload") != {
        "stop_version": 1, "lifecycle_attempt_id": attempt
    }:
        raise RuntimeError(f"correlated STOP_ACK payload is invalid: {stopped!r}")
    if process.wait(timeout=5) != 0:
        raise RuntimeError("graceful Worker shutdown failed")
    process.stdout.close()
    if process.stderr:
        process.stderr.close()

    for field, stale_value in [
        ("generation", 2),
        ("worker_id", str(uuid.uuid4())),
        ("driver_instance_id", "stale-driver"),
        ("station_id", "stale-station"),
        ("project_id", "stale-project"),
        ("installation_id", "stale-installation"),
    ]:
        verify_fence(executable, field, stale_value)

    verify_rejected_request(
        executable, lambda request: request.update(extra_scope="not-in-v1"),
        "non-14-field IPC envelope",
    )
    verify_rejected_request(
        executable, lambda request: request.update(correlation_id=str(uuid.uuid4())),
        "request with non-null correlation_id",
    )
    verify_rejected_request(
        executable, lambda request: request.update(sequence=2),
        "initialize sequence other than one",
    )
    verify_invalid_stop(
        executable, {"stop_version": 2, "lifecycle_attempt_id": str(uuid.uuid4())},
        "version",
    )
    verify_invalid_stop(
        executable, {"stop_version": 1, "lifecycle_attempt_id": "not-a-uuid"},
        "lifecycle attempt UUID",
    )
    verify_invalid_stop(executable, {"stop_version": 1}, "missing attempt ID")
    print("SNMP C Worker exact IPC v1 envelope, scope/sequence fencing, legacy shutdown rejection and correlated STOP_ACK passed")


if __name__ == "__main__":
    main()

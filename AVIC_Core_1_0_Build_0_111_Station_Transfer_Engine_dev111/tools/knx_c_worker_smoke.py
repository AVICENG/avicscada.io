#!/usr/bin/env python3
"""Framed IPC lifecycle smoke test for the KNX C Worker development harness."""
from __future__ import annotations

import json
import socket
import struct
import subprocess
import sys
import uuid
from datetime import datetime, timezone


def read_exact(stream, length: int) -> bytes:
    chunks = bytearray()
    while len(chunks) < length:
        part = stream.read(length - len(chunks))
        if not part:
            raise RuntimeError("KNX Worker closed stdout before a complete response")
        chunks.extend(part)
    return bytes(chunks)


def utc_now() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


def exchange(process: subprocess.Popen[bytes], sequence: int, kind: str,
             payload: dict, scope: dict) -> dict:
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
    encoded = json.dumps(request, separators=(",", ":")).encode("utf-8")
    process.stdin.write(struct.pack(">I", len(encoded)) + encoded)
    process.stdin.flush()
    length = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    if length == 0 or length > 1024 * 1024:
        raise RuntimeError(f"invalid response frame length: {length}")
    response = json.loads(read_exact(process.stdout, length))
    required = {
        "contract", "version", "message_id", "kind", "installation_id",
        "project_id", "station_id", "driver_instance_id", "worker_id",
        "generation", "sequence", "sent_at", "correlation_id", "payload",
    }
    if set(response) != required or response.get("correlation_id") != request["message_id"]:
        raise RuntimeError(f"response violated shared IPC v1/correlation contract: {response!r}")
    return response

def require(response: dict, expected_kind: str) -> dict:
    if response.get("kind") != expected_kind:
        raise RuntimeError(f"expected {expected_kind}, received {response!r}")
    return response.get("payload") or {}


def new_scope() -> dict:
    return {
        "installation_id": "ci-installation",
        "project_id": "ci-project",
        "station_id": "ci-station",
        "driver_instance_id": "ci-knx-driver",
        "worker_id": str(uuid.uuid4()),
        "generation": 1,
    }


def trusted_binding() -> dict:
    return {
        "artifact_id": "ci-artifact-generation-1",
        "session_id": str(uuid.uuid4()),
        "epoch": 1,
        "control_revision": 1,
    }


def verify_scope_fencing(executable: str) -> None:
    fields = {
        "generation": 2,
        "worker_id": str(uuid.uuid4()),
        "driver_instance_id": "stale-driver",
        "station_id": "stale-station",
        "project_id": "stale-project",
        "installation_id": "stale-installation",
    }
    for field, stale_value in fields.items():
        process = subprocess.Popen([executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=subprocess.PIPE, bufsize=0)
        assert process.stdin is not None and process.stdout is not None
        scope = new_scope()
        ready = exchange(process, 1, "initialize",
                         {"handshake_version": 1, "driver_id": "knxnet-ip",
                          "trusted_binding": trusted_binding()}, scope)
        if ready.get("kind") != "ready":
            raise RuntimeError(f"scope-fencing setup failed: {ready!r}")
        stale_scope = dict(scope)
        stale_scope[field] = stale_value
        request = {
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": str(uuid.uuid4()), "kind": "heartbeat",
            **stale_scope, "sequence": 2, "sent_at": utc_now(),
            "correlation_id": None,
            "payload": {"heartbeat_version": 1, "nonce": "stale-scope"},
        }
        body = json.dumps(request, separators=(",", ":")).encode("utf-8")
        process.stdin.write(struct.pack(">I", len(body)) + body)
        process.stdin.flush()
        process.stdin.close()
        code = process.wait(timeout=5)
        if code != 3:
            raise RuntimeError(f"stale {field} was not fenced; worker exit code={code}")
        process.stdout.close()
        if process.stderr is not None:
            process.stderr.close()


def verify_invalid_trusted_binding(executable: str) -> None:
    for binding in [
        {"artifact_id": "artifact", "session_id": str(uuid.uuid4()), "epoch": 0, "control_revision": 1},
        {"artifact_id": "artifact", "session_id": "not-a-uuid", "epoch": 1, "control_revision": 1},
        {"artifact_id": "artifact", "session_id": str(uuid.uuid4()), "epoch": 1, "control_revision": 0},
    ]:
        process = subprocess.Popen([executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=subprocess.PIPE, bufsize=0)
        assert process.stdin is not None
        request = {
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": str(uuid.uuid4()), "kind": "initialize",
            **new_scope(), "sequence": 1, "sent_at": utc_now(),
            "correlation_id": None,
            "payload": {"handshake_version": 1, "driver_id": "knxnet-ip",
                        "trusted_binding": binding},
        }
        body = json.dumps(request, separators=(",", ":")).encode("utf-8")
        process.stdin.write(struct.pack(">I", len(body)) + body)
        process.stdin.close()
        code = process.wait(timeout=5)
        if code != 3:
            raise RuntimeError(f"invalid trusted binding was not rejected: {binding!r}")
        if process.stdout is not None:
            process.stdout.close()
        if process.stderr is not None:
            process.stderr.close()


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: knx_c_worker_smoke.py PATH_TO_KNX_WORKER")
    executable = sys.argv[1]
    process = subprocess.Popen(
        [executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    assert process.stdin is not None and process.stdout is not None
    scope = new_scope()
    binding = trusted_binding()
    try:
        ready = exchange(process, 1, "initialize",
            {"handshake_version": 1, "driver_id": "knxnet-ip", "trusted_binding": binding}, scope)
        payload = require(ready, "ready")
        if payload.get("driver_id") != "knxnet-ip":
            raise RuntimeError("KNX Worker READY did not bind driver_id")
        capabilities = payload.get("capabilities", [])
        if "routing.receive" not in capabilities:
            raise RuntimeError("KNX Worker did not advertise implemented routing receive capability")

        heartbeat = exchange(process, 2, "heartbeat",
            {"heartbeat_version": 1, "nonce": "ci-heartbeat-1"}, scope)
        if require(heartbeat, "heartbeat_ack").get("nonce") != "ci-heartbeat-1":
            raise RuntimeError("KNX heartbeat nonce was not correlated")

        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.bind(("127.0.0.1", 0))
            local_port = probe.getsockname()[1]
        configured = exchange(process, 3, "configure",
            {"mode": "routing", "local_port": local_port, "bindings": [{"point_id": "knx-p1", "group_address": 2, "dpt": "1.001"}]}, scope)
        if require(configured, "configured").get("mode") != "routing":
            raise RuntimeError("KNX routing configuration was not accepted")
        started = exchange(process, 4, "start", {}, scope)
        if require(started, "status").get("state") != "RUNNING":
            raise RuntimeError("KNX routing socket did not start")

        # Exercise the actual multicast receive path. A local loopback telegram
        # is sent to the configured UDP port and must emerge as a decoded cEMI event.
        cemi = bytes([0x29, 0x00, 0xBC, 0xE0, 0x11, 0x01, 0x00, 0x02, 0x01, 0x00, 0x81])
        total = 6 + len(cemi)
        telegram = bytes([0x06, 0x10, 0x05, 0x30, total >> 8, total & 0xFF]) + cemi
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP) as sender:
            sender.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 1)
            sender.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_LOOP, 1)
            sender.sendto(telegram, ("224.0.23.12", local_port))
        event = exchange(process, 5, "poll", {"timeout_ms": 1500}, scope)
        event_payload = require(event, "telegram")
        if (event_payload.get("destination_address") != 2 or event_payload.get("tpdu_hex") != "0081"
                or event_payload.get("point_id") != "knx-p1" or event_payload.get("quality") != "GOOD"
                or event_payload.get("value") is not True):
            raise RuntimeError(f"KNX multicast telegram/typed point was not decoded as expected: {event_payload!r}")

        attempt = str(uuid.uuid4())
        stopped = exchange(process, 6, "stop",
            {"stop_version": 1, "lifecycle_attempt_id": attempt}, scope)
        if stopped.get("kind") != "stop_ack" or require(stopped, "stop_ack") != {
            "stop_version": 1, "lifecycle_attempt_id": attempt
        }:
            raise RuntimeError("KNX Worker STOP_ACK did not match the exact lifecycle attempt")
        process.stdin.close()
        code = process.wait(timeout=5)
        if code != 0:
            raise RuntimeError(f"KNX Worker exited with {code}: {process.stderr.read().decode(errors='replace')}")
        verify_scope_fencing(executable)
        verify_invalid_trusted_binding(executable)
        print("KNX C Worker shared IPC v1/READY/heartbeat/configure/routing multicast/typed point/correlated STOP_ACK and fencing passed")
        return 0
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)


if __name__ == "__main__":
    raise SystemExit(main())

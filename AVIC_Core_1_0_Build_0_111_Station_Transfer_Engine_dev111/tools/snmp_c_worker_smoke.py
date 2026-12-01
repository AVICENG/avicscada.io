#!/usr/bin/env python3
from __future__ import annotations
import json, struct, subprocess, sys, uuid

def read_exact(stream, size):
    result = bytearray()
    while len(result) < size:
        part = stream.read(size - len(result))
        if not part:
            raise RuntimeError("SNMP Worker closed stdout during IPC frame")
        result.extend(part)
    return bytes(result)

def exchange(process, sequence, kind, payload, scope):
    request = {"contract":"avic.driver.ipc", "version":1, "message_id":str(uuid.uuid4()), "sequence":sequence, **scope, "kind":kind, "payload":payload}
    body = json.dumps(request, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    if not 0 < size <= 1024 * 1024:
        raise RuntimeError("invalid SNMP Worker IPC frame")
    return json.loads(read_exact(process.stdout, size))

def new_scope():
    return {"installation_id":"ci-installation", "project_id":"ci-project", "station_id":"ci-station", "artifact_id":"ci-snmp-artifact", "session_id":str(uuid.uuid4()), "driver_instance_id":"ci-snmp-driver", "worker_id":str(uuid.uuid4()), "generation":1, "epoch":1, "control_revision":1}

def start(executable, scope):
    process = subprocess.Popen([executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
    ready = exchange(process, 1, "initialize", {"handshake_version":1, "driver_id":"snmp"}, scope)
    if ready.get("kind") != "ready":
        raise RuntimeError(f"READY failed: {ready!r}")
    configured = exchange(process, 2, "configure", {"remote_host":"192.0.2.10", "credential_profile":"secretstore://snmp/site-a"}, scope)
    if configured.get("kind") != "configured":
        raise RuntimeError(f"configure failed: {configured!r}")
    return process

def verify_fence(executable, field, stale_value):
    scope = new_scope()
    process = start(executable, scope)
    stale = dict(scope)
    stale[field] = stale_value
    request = {"contract":"avic.driver.ipc", "version":1, "message_id":str(uuid.uuid4()), "sequence":3, **stale, "kind":"heartbeat", "payload":{"nonce":"stale"}}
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
        raise RuntimeError(f"stale {field} was not fenced; Worker exit={code}")

def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: snmp_c_worker_smoke.py PATH_TO_WORKER")
    executable = sys.argv[1]
    scope = new_scope()
    process = start(executable, scope)
    heartbeat = exchange(process, 3, "heartbeat", {"nonce":"ci"}, scope)
    if heartbeat.get("kind") != "heartbeat_ack":
        raise RuntimeError(f"heartbeat failed: {heartbeat!r}")
    stopped = exchange(process, 4, "shutdown", {}, scope)
    if stopped.get("kind") != "status" or process.wait(timeout=5) != 0:
        raise RuntimeError("graceful Worker shutdown failed")
    process.stdout.close()
    if process.stderr:
        process.stderr.close()
    verify_fence(executable, "generation", 2)
    verify_fence(executable, "epoch", 2)
    verify_fence(executable, "control_revision", 2)
    verify_fence(executable, "artifact_id", "stale-artifact")
    verify_fence(executable, "session_id", str(uuid.uuid4()))
    verify_fence(executable, "worker_id", str(uuid.uuid4()))
    verify_fence(executable, "driver_instance_id", "stale-driver")
    verify_fence(executable, "station_id", "stale-station")
    verify_fence(executable, "project_id", "stale-project")
    verify_fence(executable, "installation_id", "stale-installation")
    print("SNMP C Worker READY/configure/heartbeat/graceful shutdown and full stale-scope fencing passed")

if __name__ == "__main__":
    main()

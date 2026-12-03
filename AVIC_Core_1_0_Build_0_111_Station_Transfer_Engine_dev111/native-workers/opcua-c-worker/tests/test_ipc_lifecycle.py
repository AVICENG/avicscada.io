import json
import struct
import subprocess
import sys
import uuid


def frame(value):
    body = json.dumps(value, separators=(",", ":"), ensure_ascii=True).encode("utf-8")
    return struct.pack(">I", len(body)) + body


def read_frame(stream):
    header = stream.read(4)
    if len(header) != 4:
        raise AssertionError(f"missing frame header: {header!r}")
    (size,) = struct.unpack(">I", header)
    if size < 1 or size > 1024 * 1024:
        raise AssertionError(f"invalid response frame size: {size}")
    body = stream.read(size)
    if len(body) != size:
        raise AssertionError("truncated response body")
    return json.loads(body)


def envelope(kind, seq, payload, scope, message_id=None):
    value = {
        "contract": "avic.driver.ipc",
        "version": 1,
        "message_id": message_id or str(uuid.uuid4()),
        "kind": kind,
        **scope,
        "sequence": seq,
        "sent_at": "2026-12-03T00:00:00Z",
        "correlation_id": None,
        "payload": payload,
    }
    return value


def main():
    binary = sys.argv[1]
    scope = {
        "installation_id": "test-installation",
        "project_id": "test-project",
        "station_id": "test-station",
        "driver_instance_id": "opcua-test-instance",
        "worker_id": str(uuid.uuid4()),
        "generation": 7,
    }
    initialize_id = str(uuid.uuid4())
    configure_id = str(uuid.uuid4())
    stop_id = str(uuid.uuid4())
    attempt_id = str(uuid.uuid4())
    commands = [
        envelope("initialize", 1, {"handshake_version": 1, "driver_id": "opcua"},
                 scope, initialize_id),
        envelope("configure", 2, {
            "endpoint": "opc.tcp://127.0.0.1:4840",
            "application_uri": "urn:avic:test:opcua-worker",
            "security_policy_uri":
                "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256",
            "security_mode": "SignAndEncrypt",
            "server_trust_ref": "trust-test-1",
            "client_identity_ref": "identity-test-1",
            "bindings": [{
                "point_id": "AHU.SupplyAirTemp",
                "namespace_uri": "urn:vendor:ahu",
                "identifier_type": "numeric",
                "identifier_value": "1024",
                "attribute_id": 13,
            }],
            "limits": {
                "connect_timeout_ms": 5000,
                "request_timeout_ms": 5000,
                "max_bindings": 128,
                "max_notifications": 4096,
                "max_payload_bytes": 65536,
                "publishing_interval_ms": 1000,
                "queue_size": 100,
                "reconnect_max_ms": 30000,
            },
        }, scope, configure_id),
        envelope("stop", 3, {
            "stop_version": 1,
            "lifecycle_attempt_id": attempt_id,
        }, scope, stop_id),
    ]
    proc = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE)
    payload = b"".join(frame(item) for item in commands)
    proc.stdin.write(payload)
    proc.stdin.close()

    ready = read_frame(proc.stdout)
    configured = read_frame(proc.stdout)
    stop_ack = read_frame(proc.stdout)
    trailing = proc.stdout.read()
    stderr = proc.stderr.read().decode("utf-8", errors="replace")
    code = proc.wait(timeout=10)

    assert ready["kind"] == "ready", ready
    assert ready["correlation_id"] == initialize_id, ready
    assert configured["kind"] == "configured", configured
    assert configured["correlation_id"] == configure_id, configured
    assert stop_ack["kind"] == "stop_ack", stop_ack
    assert stop_ack["correlation_id"] == stop_id, stop_ack
    assert stop_ack["payload"] == {
        "stop_version": 1, "lifecycle_attempt_id": attempt_id
    }, stop_ack
    assert trailing == b"", trailing
    assert code == 0, (code, stderr)
    print("opcua_worker_ipc_lifecycle=passed ready=1 configured=1 stop_ack=1 eof=1")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

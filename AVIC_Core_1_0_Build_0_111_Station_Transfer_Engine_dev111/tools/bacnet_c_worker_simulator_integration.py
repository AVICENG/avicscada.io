#!/usr/bin/env python3
"""Exercise the actual BACnet C Worker against the pinned Steve Karg bacserv."""
from __future__ import annotations

import argparse
import ipaddress
import json
import os
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from uuid import uuid4


def local_interface() -> tuple[str, str]:
    route = subprocess.run(
        ["ip", "-o", "route", "get", "192.0.2.1"],
        text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        timeout=5, check=False,
    )
    if route.returncode:
        raise RuntimeError(f"route lookup failed: {route.stderr.strip()}")
    tokens = route.stdout.split()
    interface = tokens[tokens.index("dev") + 1]
    addresses = subprocess.run(
        ["ip", "-o", "-4", "addr", "show", "dev", interface],
        text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        timeout=5, check=False,
    )
    if addresses.returncode:
        raise RuntimeError(f"IPv4 lookup failed: {addresses.stderr.strip()}")
    tokens = addresses.stdout.split()
    for index, token in enumerate(tokens[:-1]):
        if token == "inet":
            return interface, str(ipaddress.ip_interface(tokens[index + 1]).ip)
    raise RuntimeError(f"no IPv4 address on {interface}")


def exchange(process: subprocess.Popen[bytes], scope: dict, sequence: int,
             kind: str, payload: dict, *, message_id: str | None = None) -> dict:
    assert process.stdin is not None and process.stdout is not None
    message_id = message_id or str(uuid4())
    request = {
        "contract": "avic.driver.ipc", "version": 1, "message_id": message_id,
        "kind": kind, "sequence": sequence, "correlation_id": None,
        **scope, "payload": payload,
    }
    body = json.dumps(request, separators=(",", ":")).encode("utf-8")
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    header = process.stdout.read(4)
    if len(header) != 4:
        raise RuntimeError("C Worker closed IPC stdout before response header")
    length = struct.unpack(">I", header)[0]
    if not 0 < length <= 1024 * 1024:
        raise RuntimeError(f"invalid IPC response length {length}")
    raw = process.stdout.read(length)
    if len(raw) != length:
        raise RuntimeError("C Worker returned truncated IPC frame")
    response = json.loads(raw)
    if response.get("correlation_id") != message_id:
        raise RuntimeError("C Worker IPC correlation mismatch")
    if response.get("worker_id") != scope["worker_id"]:
        raise RuntimeError("C Worker identity mismatch")
    return response


def recv_exact(connection: socket.socket, length: int) -> bytes:
    chunks = bytearray()
    while len(chunks) < length:
        chunk = connection.recv(length - len(chunks))
        if not chunk:
            raise RuntimeError("Worker closed Data Plane socket before full frame")
        chunks.extend(chunk)
    return bytes(chunks)


def data_plane_ack(listener: socket.socket, expected_pid: int,
                   expected_worker_id: str) -> dict:
    listener.settimeout(5)
    connection, _ = listener.accept()
    with connection:
        credentials = connection.getsockopt(
            socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i")
        )
        peer_pid, peer_uid, peer_gid = struct.unpack("3i", credentials)
        if (peer_pid, peer_uid, peer_gid) != (expected_pid, os.getuid(), os.getgid()):
            raise RuntimeError(
                f"Data Plane peer credentials mismatch: {(peer_pid, peer_uid, peer_gid)}"
            )
        header = recv_exact(connection, 108)
        magic, major, minor, header_size, kind, flags, payload_size = struct.unpack(
            ">IHHHHII", header[:20]
        )
        worker_id = header[20:84].split(b"\\0", 1)[0].decode("ascii")
        generation, sequence, correlation = struct.unpack(">QQQ", header[84:108])
        if (magic, major, minor, header_size, kind, flags) != (
            0x4156574B, 1, 0, 108, 3, 0
        ):
            raise RuntimeError("invalid BACnet Worker Data Plane frame header")
        if worker_id != expected_worker_id or generation != 1 or sequence == 0:
            raise RuntimeError("BACnet Worker Data Plane identity/fence mismatch")
        if payload_size <= 0 or payload_size > 1_048_576:
            raise RuntimeError("invalid BACnet Worker telemetry payload length")
        payload = json.loads(recv_exact(connection, payload_size))
        if payload.get("schema_version") != 1:
            raise RuntimeError("unsupported BACnet telemetry schema")
        items = payload.get("items")
        if not isinstance(items, list) or len(items) != 1:
            raise RuntimeError("expected exactly one BACnet telemetry item")
        item = items[0]
        if (item.get("point_id") != "bacnet.device_name"
                or item.get("quality") != "GOOD"
                or item.get("sequence") != sequence
                or "value" not in item):
            raise RuntimeError(f"BACnet telemetry item failed validation: {item}")
        reply = bytearray(108)
        struct.pack_into(">IHHHHII", reply, 0, 0x4156574B, 1, 0, 108, 5, 0, 0)
        reply[20:20 + len(worker_id)] = worker_id.encode("ascii")
        struct.pack_into(">QQQ", reply, 84, generation, sequence, correlation)
        connection.sendall(reply)
        return item


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--server", required=True, type=Path)
    parser.add_argument("--worker", required=True, type=Path)
    args = parser.parse_args()
    server, worker = args.server.resolve(), args.worker.resolve()
    if not server.is_file() or not worker.is_file():
        raise SystemExit(f"missing server or worker: {server}, {worker}")

    iface, local_ipv4 = local_interface()
    server_env = os.environ.copy()
    server_env.update({
        "BACNET_IFACE": iface, "BACNET_IP_PORT": "47808",
        "BACNET_IP_BROADCAST_PORT": "47808",
    })
    server_process = subprocess.Popen(
        [str(server), "123", "AVIC-C-Worker-Integration"],
        env=server_env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True,
    )
    worker_process = None
    data_plane_listener = None
    data_plane_directory = None
    try:
        time.sleep(0.75)
        if server_process.poll() is not None:
            output, _ = server_process.communicate()
            raise RuntimeError(f"bacserv failed to start: {output[-4000:]}")

        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
            udp.bind(("0.0.0.0", 0))
            local_port = udp.getsockname()[1]
        worker_env = os.environ.copy()
        worker_env.update({"BACNET_IFACE": iface})
        scope = {
            "installation_id": "install-bacnet-c-integration",
            "project_id": "project-bacnet-c-integration",
            "station_id": "station-bacnet-c-integration",
            "driver_instance_id": "driver-bacnet-c-integration",
            "worker_id": str(uuid4()), "generation": 1,
        }
        worker_process = subprocess.Popen(
            [str(worker)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, env=worker_env, bufsize=0,
        )
        data_plane_directory = tempfile.TemporaryDirectory(prefix="avic-bacnet-dp-")
        os.chmod(data_plane_directory.name, 0o700)
        endpoint = str(Path(data_plane_directory.name) / "station.sock")
        data_plane_listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        data_plane_listener.bind(endpoint)
        os.chmod(endpoint, 0o600)
        data_plane_listener.listen(1)

        r = exchange(worker_process, scope, 1, "initialize", {})
        assert r["kind"] == "initialized", r
        r = exchange(worker_process, scope, 2, "configure", {
            "protocol": "bacnet-ip", "host": local_ipv4, "port": 47808,
            "local_port": local_port, "device_instance": 123,
            "timeout_ms": 3000,
            "data_plane": {
                "endpoint": endpoint,
                "expected_server_pid": os.getpid(),
                "connect_timeout_ms": 1000,
                "io_timeout_ms": 1000,
                "worker_id": scope["worker_id"],
                "generation": 1,
                "runtime_generation": 7,
                "epoch": 7,
                "session_id": "bacnet-simulator-session",
                "expected_server_uid": os.getuid(),
                "expected_server_gid": os.getgid(),
            },
            "point_bindings": [{
                "object_type": 8, "object_instance": 123,
                "property_id": 77, "point_id": "bacnet.device_name",
            }],
        })
        assert r["kind"] == "configured", r
        r = exchange(worker_process, scope, 3, "start", {})
        assert r["kind"] == "status" and r["payload"]["state"] == "RUNNING", r

        bad_discovery = exchange(worker_process, scope, 4, "discover", {
            "low_device_instance": 0, "high_device_instance": 4194303,
            "timeout_ms": 500, "max_devices": 16, "unreviewed_option": True,
        })
        assert bad_discovery["kind"] == "discover_error", bad_discovery
        assert bad_discovery["payload"].get("code") == "INVALID_DISCOVERY", bad_discovery
        print("discovery_unknown_field_rejected=passed")

        invalid_discovery_cases = [
            ({"low_device_instance": -1, "high_device_instance": 1,
              "timeout_ms": 500, "max_devices": 16}, "negative_low_bound"),
            ({"low_device_instance": 10, "high_device_instance": 9,
              "timeout_ms": 500, "max_devices": 16}, "reversed_instance_range"),
            ({"low_device_instance": 0, "high_device_instance": 1,
              "timeout_ms": 99, "max_devices": 16}, "timeout_below_minimum"),
            ({"low_device_instance": 0, "high_device_instance": 1,
              "timeout_ms": 500, "max_devices": 129}, "result_limit_above_maximum"),
            ({"low_device_instance": 0, "high_device_instance": 4194304,
              "timeout_ms": 500, "max_devices": 16}, "high_bound_above_protocol_limit"),
        ]
        for sequence, (payload, marker) in enumerate(invalid_discovery_cases, start=5):
            invalid = exchange(worker_process, scope, sequence, "discover", payload)
            assert invalid["kind"] == "discover_error", (marker, invalid)
            assert invalid["payload"].get("code") == "INVALID_DISCOVERY", (marker, invalid)
            print(f"discovery_{marker}_rejected=passed")

        discovery_started = time.monotonic_ns()
        discovered = exchange(worker_process, scope, 10, "discover", {
            "low_device_instance": 123, "high_device_instance": 123,
            "timeout_ms": 1500, "max_devices": 16,
        })
        discovery_wall_ms = (time.monotonic_ns() - discovery_started) // 1_000_000
        assert discovered["kind"] == "discover_result", discovered
        worker_elapsed_ms = discovered["payload"]["elapsed_ms"]
        assert 1300 <= worker_elapsed_ms <= 2200, discovered
        assert abs(worker_elapsed_ms - discovery_wall_ms) <= 250, {
            "worker_elapsed_ms": worker_elapsed_ms,
            "discovery_wall_ms": discovery_wall_ms,
        }
        assert discovered["payload"]["complete"] is True, discovered
        devices = discovered["payload"]["devices"]
        assert any(item["device_instance"] == 123 for item in devices), discovered
        assert all(0 <= item["device_instance"] <= 4194303 for item in devices)
        assert all(item["vendor_id"] >= 0 and item["max_apdu"] > 0 for item in devices)
        print("actual_c_worker_who_is_iam_discovery=passed")
        print(f"discovered_device_count={len(devices)}")
        print(f"discovery_elapsed_ms={worker_elapsed_ms} wall_elapsed_ms={discovery_wall_ms}")

        rejected = exchange(worker_process, scope, 11, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 77, "timeout_ms": 3000,
            "unreviewed_option": True,
        })
        assert rejected["kind"] == "read_error", rejected
        assert rejected["payload"].get("code") == "INVALID_READ", rejected
        print("read_unknown_field_rejected=passed")

        invalid_index = exchange(worker_process, scope, 12, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 76, "array_index": -1,
            "timeout_ms": 3000,
        })
        assert invalid_index["kind"] == "read_error", invalid_index
        assert invalid_index["payload"].get("code") == "INVALID_READ", invalid_index
        print("read_negative_array_index_rejected=passed")

        oversized_index = exchange(worker_process, scope, 13, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 76, "array_index": 4294967296,
            "timeout_ms": 3000,
        })
        assert oversized_index["kind"] == "read_error", oversized_index
        assert oversized_index["payload"].get("code") == "INVALID_READ", oversized_index
        print("read_uint32_overflow_array_index_rejected=passed")

        # The pinned bacserv returns a real ReadProperty ACK. The real BACnet
        # C Worker must decode it, publish the mapped point over the authenticated
        # UDS Data Plane contract, and wait for an identity/fence-matched ACK.
        probe_errors: list[BaseException] = []
        probe_items: list[dict] = []

        def run_data_plane_probe() -> None:
            try:
                probe_items.append(data_plane_ack(
                    data_plane_listener, worker_process.pid, scope["worker_id"]
                ))
            except BaseException as exc:
                probe_errors.append(exc)

        probe_thread = threading.Thread(target=run_data_plane_probe, daemon=True)
        probe_thread.start()
        ack = exchange(worker_process, scope, 14, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 77, "timeout_ms": 3000,
        })
        probe_thread.join(timeout=6)
        if probe_thread.is_alive():
            raise RuntimeError("BACnet Worker did not complete Data Plane delivery")
        if probe_errors:
            raise RuntimeError(f"BACnet Data Plane admission probe failed: {probe_errors[0]}")
        if ack["kind"] != "read_result" or ack["payload"].get("telemetry_delivery") != "ingress_admitted":
            raise RuntimeError(f"BACnet ReadProperty was not admitted by Data Plane: {ack}")
        if len(probe_items) != 1:
            raise RuntimeError("BACnet Data Plane probe did not receive exactly one point")
        print("actual_bacnet_c_worker_read_property_to_authenticated_uds_delivery=passed")
        print(f"bacnet_telemetry_point={probe_items[0]['point_id']}")

        indexed = exchange(worker_process, scope, 15, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 76, "array_index": 1,
            "timeout_ms": 3000,
        })
        if indexed["kind"] != "read_error" or indexed["payload"].get("code") != "TELEMETRY_INGRESS_REJECTED":
            raise RuntimeError(f"indexed ReadProperty response was not fail-closed: {indexed}")
        print("actual_c_worker_read_property_array_index_decoded_runtime_ingress_rejected=passed")

        error = exchange(worker_process, scope, 16, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 511, "timeout_ms": 3000,
        })
        if error["kind"] != "read_error" or error["payload"].get("code") != "BACNET_ERROR":
            raise RuntimeError(f"actual C Worker did not preserve BACnet Error: {error}")
        print("actual_c_worker_read_property_error=passed")

        stop_id = str(uuid4())
        attempt_id = str(uuid4())
        stopped = exchange(worker_process, scope, 17, "stop", {
            "stop_version": 1,
            "lifecycle_attempt_id": attempt_id,
        }, message_id=stop_id)
        assert stopped["kind"] == "stop_ack", stopped
        assert stopped["correlation_id"] == stop_id, stopped
        assert stopped["payload"] == {
            "stop_version": 1,
            "lifecycle_attempt_id": attempt_id,
        }, stopped
        assert worker_process.poll() is None, "Worker must wait for Supervisor stdin EOF after STOP ACK"
        worker_process.stdin.close()
        exit_code = worker_process.wait(timeout=5)
        if exit_code:
            stderr = worker_process.stderr.read().decode("utf-8", "replace")
            raise RuntimeError(f"C Worker exited {exit_code}: {stderr[-4000:]}")
        worker_process = None
        return 0
    finally:
        if data_plane_listener is not None:
            data_plane_listener.close()
        if data_plane_directory is not None:
            data_plane_directory.cleanup()
        if worker_process is not None and worker_process.poll() is None:
            worker_process.kill()
            worker_process.wait(timeout=5)
        if server_process.poll() is None:
            server_process.terminate()
        try:
            output, _ = server_process.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            server_process.kill()
            output, _ = server_process.communicate(timeout=5)
        if output:
            print("bacserv_log:", output[-4000:], file=sys.stderr)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, RuntimeError, subprocess.TimeoutExpired, AssertionError) as exc:
        print(f"BACnet C Worker simulator integration failed: {exc}", file=sys.stderr)
        raise SystemExit(1)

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
             kind: str, payload: dict) -> dict:
    assert process.stdin is not None and process.stdout is not None
    message_id = str(uuid4())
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


def assert_worker_rejects_stale_generation(worker: Path) -> None:
    """The C Worker must terminate on an IPC frame from an old process generation."""
    scope = {
        "installation_id": "install-generation-negative",
        "project_id": "project-generation-negative",
        "station_id": "station-generation-negative",
        "driver_instance_id": "driver-generation-negative",
        "worker_id": str(uuid4()),
        "generation": 9,
    }
    process = subprocess.Popen(
        [str(worker)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    try:
        initialized = exchange(process, scope, 1, "initialize", {})
        if initialized.get("kind") != "initialized":
            raise RuntimeError(f"generation fixture failed to initialize: {initialized}")
        stale = {
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": str(uuid4()), "kind": "configure", "sequence": 2,
            "correlation_id": None, **{**scope, "generation": 8},
            "payload": {},
        }
        body = json.dumps(stale, separators=(",", ":")).encode("utf-8")
        assert process.stdin is not None
        process.stdin.write(struct.pack(">I", len(body)) + body)
        process.stdin.flush()
        process.stdin.close()
        exit_code = process.wait(timeout=5)
        if exit_code != 3:
            stderr = process.stderr.read().decode("utf-8", "replace") if process.stderr else ""
            raise RuntimeError(
                f"stale-generation frame was not rejected (exit={exit_code}): {stderr[-2000:]}"
            )
        if process.stdout is not None and process.stdout.read():
            raise RuntimeError("C Worker emitted a response to a stale-generation frame")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)


def assert_worker_rejects_replayed_sequence(worker: Path) -> None:
    """The C Worker must reject duplicate inbound sequence numbers."""
    scope = {
        "installation_id": "install-sequence-negative",
        "project_id": "project-sequence-negative",
        "station_id": "station-sequence-negative",
        "driver_instance_id": "driver-sequence-negative",
        "worker_id": str(uuid4()),
        "generation": 1,
    }
    process = subprocess.Popen(
        [str(worker)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    try:
        initialized = exchange(process, scope, 1, "initialize", {})
        if initialized.get("kind") != "initialized":
            raise RuntimeError(f"sequence fixture failed to initialize: {initialized}")
        replay = {
            "contract": "avic.driver.ipc", "version": 1,
            "message_id": str(uuid4()), "kind": "configure", "sequence": 1,
            "correlation_id": None, **scope, "payload": {},
        }
        body = json.dumps(replay, separators=(",", ":")).encode("utf-8")
        assert process.stdin is not None
        process.stdin.write(struct.pack(">I", len(body)) + body)
        process.stdin.flush()
        process.stdin.close()
        exit_code = process.wait(timeout=5)
        if exit_code != 3:
            stderr = process.stderr.read().decode("utf-8", "replace") if process.stderr else ""
            raise RuntimeError(
                f"replayed sequence was not rejected (exit={exit_code}): {stderr[-2000:]}"
            )
        if process.stdout is not None and process.stdout.read():
            raise RuntimeError("C Worker emitted a response to a replayed IPC sequence")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)


def assert_worker_rejects_write_commands(worker: Path) -> None:
    """An actual C Worker must reject writes and remain alive/read-only."""
    scope = {
        "installation_id": "install-write-negative",
        "project_id": "project-write-negative",
        "station_id": "station-write-negative",
        "driver_instance_id": "driver-write-negative",
        "worker_id": str(uuid4()),
        "generation": 1,
    }
    process = subprocess.Popen(
        [str(worker)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    try:
        initialized = exchange(process, scope, 1, "initialize", {})
        if initialized.get("kind") != "initialized":
            raise RuntimeError(f"write-negative fixture failed to initialize: {initialized}")
        denied = exchange(process, scope, 2, "write", {
            "point_id": "supply-air-temperature",
            "value": 22.0,
        })
        if denied.get("kind") != "error" or denied.get("payload", {}).get("code") != "WRITE_DISABLED":
            raise RuntimeError(f"C Worker did not fail closed on write: {denied}")
        status = exchange(process, scope, 3, "get_status", {})
        if status.get("kind") != "status" or status.get("payload", {}).get("write_supported") is not False:
            raise RuntimeError(f"C Worker status did not preserve read-only contract: {status}")
        stopped = exchange(process, scope, 4, "shutdown", {})
        if stopped.get("kind") != "status" or stopped.get("payload", {}).get("shutdown") is not True:
            raise RuntimeError(f"C Worker failed controlled shutdown after denied write: {stopped}")
        if process.wait(timeout=5) != 0:
            stderr = process.stderr.read().decode("utf-8", "replace") if process.stderr else ""
            raise RuntimeError(f"C Worker did not exit cleanly after shutdown: {stderr[-2000:]}")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--server", required=True, type=Path)
    parser.add_argument("--worker", required=True, type=Path)
    args = parser.parse_args()
    server, worker = args.server.resolve(), args.worker.resolve()
    if not server.is_file() or not worker.is_file():
        raise SystemExit(f"missing server or worker: {server}, {worker}")

    assert_worker_rejects_stale_generation(worker)
    print("actual_c_worker_stale_generation_rejection=passed")
    assert_worker_rejects_replayed_sequence(worker)
    print("actual_c_worker_replayed_sequence_rejection=passed")
    assert_worker_rejects_write_commands(worker)
    print("actual_c_worker_write_disabled=passed")

    iface, local_ipv4 = local_interface()
    server_env = os.environ.copy()
    server_env.update({
        "BACNET_IFACE": iface, "BACNET_IP_PORT": "47808",
        "BACNET_IP_BROADCAST_PORT": "47808", "BACNET_IP_DEBUG": "1",
    })
    server_process = subprocess.Popen(
        [str(server), "123", "AVIC-C-Worker-Integration"],
        env=server_env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True,
    )
    worker_process = None
    try:
        time.sleep(1.5)
        if server_process.poll() is not None:
            output, _ = server_process.communicate()
            raise RuntimeError(f"bacserv failed to start: {output[-4000:]}")

        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
            udp.bind(("0.0.0.0", 0))
            local_port = udp.getsockname()[1]
        worker_env = os.environ.copy()
        worker_env.update({
            "BACNET_IFACE": iface,
            "BACNET_IP_BROADCAST_PORT": "47808",
        })
        # Worker stdout is the length-prefixed AVIC IPC channel. The upstream
        # BACnet/IP debug printer writes BVLC diagnostics to stdout on Linux;
        # enabling it here corrupts the next IPC frame header (e.g. "BVLC").
        # Keep packet diagnostics on bacserv only; never enable stack debug in
        # the supervised Worker process. Worker errors remain available on stderr.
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
        r = exchange(worker_process, scope, 1, "initialize", {})
        assert r["kind"] == "initialized", r
        r = exchange(worker_process, scope, 2, "configure", {
            "protocol": "bacnet-ip", "host": local_ipv4, "port": 47808,
            "local_port": local_port, "device_instance": 123,
            "timeout_ms": 3000,
            "interface_name": iface, "interface_ipv4": local_ipv4,
        })
        assert r["kind"] == "configured", r
        r = exchange(worker_process, scope, 3, "start", {})
        assert r["kind"] == "status" and r["payload"]["state"] == "RUNNING", r

        discovered = exchange(worker_process, scope, 4, "discover", {
            "timeout_ms": 1500, "max_results": 16,
            "low_limit": 123, "high_limit": 123,
        })
        if discovered["kind"] != "discovery_result":
            raise RuntimeError(f"BACnet C Worker Who-Is failed: {discovered}")
        devices = discovered["payload"].get("devices", [])
        target = next((item for item in devices if item.get("device_instance") == 123), None)
        if target is None:
            if worker_process.poll() is None:
                worker_process.terminate()
            try:
                _, worker_error = worker_process.communicate(timeout=3)
            except subprocess.TimeoutExpired:
                worker_process.kill()
                _, worker_error = worker_process.communicate(timeout=3)
            if server_process.poll() is None:
                server_process.terminate()
            try:
                server_output, _ = server_process.communicate(timeout=3)
            except subprocess.TimeoutExpired:
                server_process.kill()
                server_output, _ = server_process.communicate(timeout=3)
            worker_diagnostics = (
                worker_error.decode("utf-8", "replace") if worker_error else ""
            )
            raise RuntimeError(
                "bacserv Device Instance 123 not found by C Who-Is: "
                f"{devices}; interface={iface}/{local_ipv4}; "
                f"worker_local_port={local_port}; "
                f"worker_bacnet_debug={worker_diagnostics[-3000:]}; "
                f"bacserv_output={(server_output or '')[-3000:]}"
            )
        if target.get("ip") != local_ipv4 or target.get("port") != 47808:
            raise RuntimeError(f"Who-Is returned incorrect source endpoint: {target}")
        if not isinstance(target.get("vendor_id"), int) or not 0 <= target["vendor_id"] <= 65535:
            raise RuntimeError(f"Who-Is returned invalid Vendor ID: {target}")
        print("actual_c_worker_who_is_i_am=passed")
        print(f"discovered_device={target}")

        ack = exchange(worker_process, scope, 5, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 77, "timeout_ms": 3000,
        })
        if ack["kind"] != "read_result":
            raise RuntimeError(f"actual C Worker failed ReadProperty ACK: {ack}")
        typed = ack["payload"]["typed_value"]
        if typed.get("value_type") != "character_string" or not typed.get("value"):
            raise RuntimeError(f"unexpected Device Object_Name value: {typed}")
        print("actual_c_worker_read_property_ack=passed")
        print(f"device_object_name={typed['value']}")

        # Read the remaining standard Device Object identity fields through C.
        for sequence, property_id, property_name in (
            (6, 121, "vendor_name"),
            (7, 70, "model_name"),
            (8, 44, "firmware_revision"),
        ):
            identity = exchange(worker_process, scope, sequence, "read", {
                "host": local_ipv4, "device_instance": 123, "object_type": 8,
                "object_instance": 123, "property_id": property_id,
                "timeout_ms": 3000,
            })
            if identity["kind"] != "read_result":
                raise RuntimeError(f"Device {property_name} ReadProperty failed: {identity}")
            identity_value = identity["payload"]["typed_value"]
            if identity_value.get("value_type") != "character_string":
                raise RuntimeError(f"Device {property_name} is not a BACnet character string: {identity_value}")
            print(f"device_{property_name}={identity_value.get('value', '')}")

        # BACnet array index 0 returns the array length; index 1 returns
        # the first Object_Identifier. Both are read-only ReadProperty requests.
        object_count = exchange(worker_process, scope, 9, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 76, "array_index": 0,
            "timeout_ms": 3000,
        })
        if object_count["kind"] != "read_result":
            raise RuntimeError(f"Device Object_List array length read failed: {object_count}")
        count_value = object_count["payload"]["typed_value"]
        if count_value.get("value_type") != "unsigned" or count_value.get("value", 0) < 1:
            raise RuntimeError(f"invalid Device Object_List array length: {count_value}")
        print(f"device_object_list_count={count_value['value']}")

        first_object = exchange(worker_process, scope, 10, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 76, "array_index": 1,
            "timeout_ms": 3000,
        })
        if first_object["kind"] != "read_result":
            raise RuntimeError(f"Device Object_List[1] read failed: {first_object}")
        object_value = first_object["payload"]["typed_value"]
        if (object_value.get("value_type") != "object_identifier"
                or object_value.get("value", {}).get("object_type") != 8
                or object_value.get("value", {}).get("object_instance") != 123):
            raise RuntimeError(f"unexpected first Device Object_List entry: {object_value}")
        print("actual_c_worker_read_object_list_array=passed")

        error = exchange(worker_process, scope, 11, "read", {
            "host": local_ipv4, "device_instance": 123, "object_type": 8,
            "object_instance": 123, "property_id": 511, "timeout_ms": 3000,
        })
        if error["kind"] != "read_error" or error["payload"].get("code") != "BACNET_ERROR":
            raise RuntimeError(f"actual C Worker did not preserve BACnet Error: {error}")
        print("actual_c_worker_read_property_error=passed")

        stopped = exchange(worker_process, scope, 12, "shutdown", {})
        assert stopped["payload"]["shutdown"] is True, stopped
        worker_process.stdin.close()
        exit_code = worker_process.wait(timeout=5)
        if exit_code:
            stderr = worker_process.stderr.read().decode("utf-8", "replace")
            raise RuntimeError(f"C Worker exited {exit_code}: {stderr[-4000:]}")
        worker_process = None
        return 0
    finally:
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

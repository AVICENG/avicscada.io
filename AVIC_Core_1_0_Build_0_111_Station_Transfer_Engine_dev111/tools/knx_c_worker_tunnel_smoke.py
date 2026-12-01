#!/usr/bin/env python3
"""KNXnet/IP tunneling process test against a deterministic local UDP router simulator."""
from __future__ import annotations

import json
import socket
import struct
import subprocess
import sys
import threading
import uuid


def read_exact(stream, length: int) -> bytes:
    data = bytearray()
    while len(data) < length:
        part = stream.read(length - len(data))
        if not part:
            raise RuntimeError("KNX Worker closed stdout during a framed response")
        data.extend(part)
    return bytes(data)


def exchange(process, sequence: int, kind: str, payload: dict, scope: dict) -> dict:
    request = {
        "contract": "avic.driver.ipc", "version": 1,
        "message_id": str(uuid.uuid4()), "sequence": sequence,
        **scope, "kind": kind, "payload": payload,
    }
    body = json.dumps(request, separators=(",", ":")).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    if not 0 < size <= 1024 * 1024:
        raise RuntimeError(f"invalid response size {size}")
    return json.loads(read_exact(process.stdout, size))


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: knx_c_worker_tunnel_smoke.py PATH_TO_KNX_WORKER")
    server = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    server.bind(("127.0.0.1", 0))
    server.settimeout(5)
    server_port = server.getsockname()[1]
    client_endpoint = {}
    connected = threading.Event()
    ack_sequences: list[int] = []
    disconnected = threading.Event()
    server_errors: list[str] = []

    def router() -> None:
        try:
            while not disconnected.is_set():
                packet, peer = server.recvfrom(65535)
                if len(packet) < 6 or packet[0:2] != b"\x06\x10":
                    continue
                service = struct.unpack(">H", packet[2:4])[0]
                body = packet[6:]
                if service == 0x0205:
                    if len(body) != 12 or body[0:2] != b"\x08\x01":
                        raise RuntimeError("invalid KNX CONNECT_REQUEST HPAI/CRI")
                    address = socket.inet_ntoa(body[2:6])
                    port = struct.unpack(">H", body[6:8])[0]
                    client_endpoint["value"] = (address, port)
                    response_body = (
                        bytes([7, 0, 8, 1, 127, 0, 0, 1])
                        + struct.pack(">H", server_port)
                        + bytes([4, 4, 2, 0])
                    )
                    response = b"\x06\x10\x02\x06" + struct.pack(">H", 6 + len(response_body)) + response_body
                    server.sendto(response, peer)
                    connected.set()
                elif service == 0x0421:
                    if len(body) == 4 and body[0] == 4 and body[1] == 7 and body[3] == 0:
                        ack_sequences.append(body[2])
                elif service == 0x0207:
                    response_body = bytes([7, 0])
                    response = b"\\x06\\x10\\x02\\x08" + struct.pack(">H", 8) + response_body
                    server.sendto(response, peer)
                elif service == 0x0209:
                    response_body = bytes([7, 0])
                    response = b"\x06\x10\x02\x0a" + struct.pack(">H", 8) + response_body
                    server.sendto(response, peer)
                    disconnected.set()
                    return
        except socket.timeout:
            server_errors.append("router simulator timed out")
        except Exception as exc:  # surfaced in the main thread
            server_errors.append(str(exc))

    thread = threading.Thread(target=router, daemon=True)
    thread.start()
    process = subprocess.Popen(
        [sys.argv[1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    assert process.stdin is not None and process.stdout is not None
    scope = {
        "installation_id": "ci-installation", "project_id": "ci-project",
        "station_id": "ci-station", "artifact_id": "ci-artifact-generation-9",
        "session_id": str(uuid.uuid4()), "epoch": 4, "control_revision": 1,
        "driver_instance_id": "ci-knx-tunnel",
        "worker_id": str(uuid.uuid4()), "generation": 9,
    }
    try:
        ready = exchange(process, 1, "initialize",
            {"handshake_version": 1, "driver_id": "knxnet-ip"}, scope)
        if ready.get("kind") != "ready":
            raise RuntimeError(f"KNX Worker did not negotiate READY: {ready!r}")
        configured = exchange(process, 2, "configure", {
            "mode": "tunneling", "remote_host": "127.0.0.1",
            "remote_port": server_port, "connect_timeout_ms": 2000,
            "bindings": [{"point_id": "knx-p1", "group_address": 2, "dpt": "1.001"}],
        }, scope)
        if configured.get("kind") != "configured":
            raise RuntimeError(f"KNX tunneling configuration failed: {configured!r}")
        started = exchange(process, 3, "start", {}, scope)
        if started.get("kind") != "status" or not connected.wait(2):
            raise RuntimeError(f"KNX CONNECT_REQUEST/RESPONSE failed: {started!r}")

        cemi = bytes([0x29, 0x00, 0xBC, 0xE0, 0x11, 0x01, 0x00, 0x02, 0x01, 0x00, 0x81])
        body = bytes([4, 7, 0, 0]) + cemi
        packet = b"\x06\x10\x04\x20" + struct.pack(">H", 6 + len(body)) + body
        server.sendto(packet, client_endpoint["value"])
        telegram = exchange(process, 4, "poll", {"timeout_ms": 1500}, scope)
        payload = telegram.get("payload") or {}
        if (telegram.get("kind") != "telegram" or payload.get("tpdu_hex") != "0081"
                or payload.get("point_id") != "knx-p1" or payload.get("quality") != "GOOD"
                or payload.get("value") is not True):
            raise RuntimeError(f"KNX tunneling typed point decode failed: {telegram!r}")
        if not any(seq == 0 for seq in ack_sequences):
            raise RuntimeError("KNX tunneling ACK for sequence 0 was not received")

        # The same sequence is ACKed but must never be republished.
        server.sendto(packet, client_endpoint["value"])
        duplicate = exchange(process, 5, "poll", {"timeout_ms": 1500}, scope)
        if duplicate.get("kind") != "duplicate_frame":
            raise RuntimeError(f"duplicate tunneling sequence was not fenced: {duplicate!r}")
        if ack_sequences.count(0) < 2:
            raise RuntimeError("duplicate KNX tunneling frame was not ACKed")

        # Preserve a telegram that arrives while connection-state keepalive is in flight.
        body_next = bytes([4, 7, 1, 0]) + cemi
        packet_next = b"\\x06\\x10\\x04\\x20" + struct.pack(">H", 6 + len(body_next)) + body_next
        server.sendto(packet_next, client_endpoint["value"])
        keepalive = exchange(process, 6, "keepalive", {"timeout_ms": 1000}, scope)
        if keepalive.get("kind") != "keepalive_ack":
            raise RuntimeError(f"KNX connection-state keepalive failed: {keepalive!r}")
        next_telegram = exchange(process, 7, "poll", {"timeout_ms": 500}, scope)
        if next_telegram.get("kind") != "telegram" or (next_telegram.get("payload") or {}).get("tpdu_hex") != "0081":
            raise RuntimeError(f"telegram interleaved with keepalive was lost: {next_telegram!r}")
        if 1 not in ack_sequences:
            raise RuntimeError("KNX sequence 1 was not ACKed after keepalive")

        stopped = exchange(process, 8, "stop", {}, scope)
        if stopped.get("kind") != "status" or not disconnected.wait(2):
            raise RuntimeError(f"KNX DISCONNECT_REQUEST/RESPONSE failed: {stopped!r}")
        exchange(process, 9, "shutdown", {}, scope)
        process.stdin.close()
        code = process.wait(timeout=5)
        if code != 0:
            raise RuntimeError(f"KNX Worker exited with {code}: {process.stderr.read().decode(errors='replace')}")
        if server_errors:
            raise RuntimeError("; ".join(server_errors))
        print("KNX C Worker tunneling CONNECT/READY/telegram/ACK/duplicate-fence/DISCONNECT passed")
        return 0
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        server.close()


if __name__ == "__main__":
    raise SystemExit(main())

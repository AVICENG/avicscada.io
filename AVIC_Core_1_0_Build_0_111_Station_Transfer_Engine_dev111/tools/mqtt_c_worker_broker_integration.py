#!/usr/bin/env python3
"""Linux integration test: MQTT/TLS broker -> C Worker -> authenticated UDS ingress.

The UDS peer is a test harness, not the Rust Station Runtime. It validates the
real Worker Data Plane v1 frame and returns the protocol ACK.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import queue
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import uuid

HEADER_SIZE = 108
MAGIC = 0x4156574B
MAX_FRAME = 1024 * 1024


def run(command: list[str], *, timeout: int = 15) -> None:
    result = subprocess.run(command, capture_output=True, text=True, timeout=timeout)
    if result.returncode:
        raise RuntimeError(
            f"command failed ({result.returncode}): {command!r}\n"
            f"stdout:\n{result.stdout[-3000:]}\nstderr:\n{result.stderr[-3000:]}"
        )


def read_exact(stream, length: int) -> bytes:
    data = bytearray()
    while len(data) < length:
        chunk = stream.read(length - len(data))
        if not chunk:
            raise RuntimeError("MQTT C Worker closed stdout during IPC response")
        data.extend(chunk)
    return bytes(data)


def read_ipc(process: subprocess.Popen) -> dict:
    assert process.stdout is not None
    size = struct.unpack(">I", read_exact(process.stdout, 4))[0]
    if not 0 < size <= MAX_FRAME:
        raise RuntimeError(f"invalid IPC frame size: {size}")
    return json.loads(read_exact(process.stdout, size))


def write_ipc(process: subprocess.Popen, scope: dict, sequence: int,
              kind: str, payload: dict) -> str:
    assert process.stdin is not None
    message_id = str(uuid.uuid4())
    envelope = {
        "contract": "avic.driver.ipc",
        "version": 1,
        "message_id": message_id,
        "kind": kind,
        **scope,
        "sequence": sequence,
        "payload": payload,
    }
    body = json.dumps(envelope, separators=(",", ":"), ensure_ascii=True).encode()
    process.stdin.write(struct.pack(">I", len(body)) + body)
    process.stdin.flush()
    return message_id


def request(process: subprocess.Popen, scope: dict, sequence: int,
            kind: str, payload: dict, timeout: float = 10.0) -> dict:
    correlation = write_ipc(process, scope, sequence, kind, payload)
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        response = read_ipc(process)
        if response.get("correlation_id") != correlation:
            # Connection/status/fault events are asynchronous and have no request correlation.
            continue
        if response.get("worker_id") != scope["worker_id"] or response.get("generation") != scope["generation"]:
            raise RuntimeError(f"IPC scope mismatch: {response!r}")
        return response
    raise TimeoutError(f"no correlated response for {kind}")


def make_ack(frame: bytes) -> bytes:
    if len(frame) < HEADER_SIZE or struct.unpack_from(">I", frame, 0)[0] != MAGIC:
        raise RuntimeError("Runtime harness received an invalid Data Plane frame")
    kind = struct.unpack_from(">H", frame, 10)[0]
    if kind != 3:
        raise RuntimeError(f"expected TELEMETRY_BATCH kind=3, got {kind}")
    payload_length = struct.unpack_from(">I", frame, 16)[0]
    if len(frame) != HEADER_SIZE + payload_length:
        raise RuntimeError("Data Plane frame length mismatch")
    ack = bytearray(HEADER_SIZE)
    struct.pack_into(">IHHHHII", ack, 0, MAGIC, 1, 0, HEADER_SIZE, 5, 0, 0)
    ack[20:84] = frame[20:84]
    ack[84:108] = frame[84:108]
    return bytes(ack)


class RuntimeIngressHarness:
    def __init__(self, path: str):
        self.path = path
        self.frames: queue.Queue[tuple[dict, bytes]] = queue.Queue()
        self.errors: queue.Queue[str] = queue.Queue()
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(path)
        os.chmod(path, 0o600)
        self.listener.listen(8)
        self.listener.settimeout(0.25)
        self.stop_event = threading.Event()
        self.thread = threading.Thread(target=self._serve, daemon=True)
        self.thread.start()

    def _serve(self) -> None:
        while not self.stop_event.is_set():
            try:
                connection, _ = self.listener.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            with connection:
                try:
                    connection.settimeout(5)
                    header = bytearray()
                    while len(header) < HEADER_SIZE:
                        part = connection.recv(HEADER_SIZE - len(header))
                        if not part:
                            raise RuntimeError("truncated Data Plane header")
                        header.extend(part)
                    payload_length = struct.unpack_from(">I", header, 16)[0]
                    if payload_length > MAX_FRAME:
                        raise RuntimeError("Data Plane payload exceeds test bound")
                    payload = bytearray()
                    while len(payload) < payload_length:
                        part = connection.recv(payload_length - len(payload))
                        if not part:
                            raise RuntimeError("truncated Data Plane payload")
                        payload.extend(part)
                    frame = bytes(header + payload)
                    decoded = json.loads(payload)
                    self.frames.put((decoded, frame))
                    connection.sendall(make_ack(frame))
                except Exception as exc:  # surfaced to the test thread
                    self.errors.put(str(exc))

    def close(self) -> None:
        self.stop_event.set()
        self.listener.close()
        self.thread.join(timeout=2)


def wait_tcp(host: str, port: int, process: subprocess.Popen, timeout: float = 10.0) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if process.poll() is not None:
            output = ""
            if process.stdout is not None:
                output = process.stdout.read()
            raise RuntimeError(
                f"mosquitto exited early with code {process.returncode}; "
                f"broker output:\\n{output[-4000:]}"
            )
        try:
            with socket.create_connection((host, port), timeout=0.2):
                return
        except OSError:
            time.sleep(0.1)
    raise TimeoutError("Mosquitto TLS listener did not become ready")


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: mqtt_c_worker_broker_integration.py PATH_TO_MQTT_C_WORKER")
    executable = str(Path(sys.argv[1]).resolve())
    for tool in ("openssl", "mosquitto", "mosquitto_pub"):
        if not shutil.which(tool):
            raise RuntimeError(f"required integration-test executable is missing: {tool}")
    if not Path(executable).is_file():
        raise RuntimeError(f"MQTT C Worker executable not found: {executable}")

    with tempfile.TemporaryDirectory(prefix="avic-mqtt-it-") as directory:
        root = Path(directory)
        ca_key, ca_cert = root / "ca.key", root / "ca.crt"
        server_key, server_csr, server_cert = root / "server.key", root / "server.csr", root / "server.crt"
        extensions, broker_conf = root / "server.ext", root / "mosquitto.conf"
        socket_path = str(root / "runtime.sock")
        if len(socket_path.encode()) > 100:
            raise RuntimeError(f"temporary UDS path is too long: {socket_path}")

        run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
             "-keyout", str(ca_key), "-out", str(ca_cert), "-subj", "/CN=AVIC-MQTT-Test-CA",
             "-days", "1"])
        run(["openssl", "req", "-newkey", "rsa:2048", "-nodes",
             "-keyout", str(server_key), "-out", str(server_csr), "-subj", "/CN=localhost"])
        extensions.write_text("subjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n")
        run(["openssl", "x509", "-req", "-in", str(server_csr), "-CA", str(ca_cert),
             "-CAkey", str(ca_key), "-CAcreateserial", "-out", str(server_cert),
             "-days", "1", "-extfile", str(extensions)])

        port = 18884 + (os.getpid() % 1000)
        broker_conf.write_text(
            f"listener {port} 127.0.0.1\n"
            f"cafile {ca_cert}\ncertfile {server_cert}\nkeyfile {server_key}\n"
            "allow_anonymous true\npersistence false\n"
        )
        # Mosquitto may run under a different service identity in CI. The
        # TemporaryDirectory default is owner-only (0700), which prevents the
        # broker from traversing the directory to open its config. This is an
        # ephemeral test fixture, so grant read/traverse access only here.
        root.chmod(0o755)
        broker_conf.chmod(0o644)
        server_key.chmod(0o644)

        broker = subprocess.Popen(
            ["mosquitto", "-c", str(broker_conf), "-v"],

            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        worker = None
        ingress = None
        try:
            wait_tcp("127.0.0.1", port, broker)
            # Retained QoS 1 publication makes the message available as soon as
            # the Worker completes its subscription; no arbitrary sleep is needed.
            run(["mosquitto_pub", "-h", "localhost", "-p", str(port),
                 "--cafile", str(ca_cert), "-t", "site/ahu/temperature",
                 "-q", "1", "-r", "-m", "21.75"])

            ingress = RuntimeIngressHarness(socket_path)
            scope = {
                "installation_id": "mqtt-it-installation",
                "project_id": "mqtt-it-project",
                "station_id": "mqtt-it-station",
                "driver_instance_id": "mqtt-it-driver",
                "worker_id": str(uuid.uuid4()),
                "generation": 1,
            }
            env = {
                key: value for key, value in os.environ.items()
                if key.upper() in {"PATH", "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "TMPDIR", "LANG", "LC_ALL"}
            }
            worker = subprocess.Popen(
                [executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=subprocess.PIPE, bufsize=0, shell=False, env=env,
            )
            ready = request(worker, scope, 1, "initialize",
                            {"handshake_version": 1, "driver_id": "mqtt"})
            if ready.get("kind") != "ready":
                raise RuntimeError(f"Supervisor READY handshake failed: {ready!r}")
            config = {
                "host": "localhost",
                "client_id": f"avic-mqtt-it-{os.getpid()}",
                "port": port,
                "keepalive": 30,
                "mqtt_version": "3.1.1",
                "tls_ca_file": str(ca_cert),
                "bindings": [{
                    "point_id": "ahu.supply_air_temperature",
                    "topic": "site/ahu/temperature",
                    "qos": 1,
                    "decoder": "json-number",
                }],
                "data_plane": {
                    "endpoint": socket_path,
                    "expected_server_pid": os.getpid(),
                    "connect_timeout_ms": 1000,
                    "io_timeout_ms": 1000,
                    "worker_id": scope["worker_id"],
                    "generation": 1,
                    "runtime_generation": 1,
                    "epoch": 1,
                    "session_id": "mqtt-it-session",
                    "expected_server_uid": os.getuid(),
                    "expected_server_gid": os.getgid(),
                },
            }
            configured = request(worker, scope, 2, "configure", config)
            if configured.get("kind") != "configured":
                raise RuntimeError(f"MQTT configure failed: {configured!r}")
            started = request(worker, scope, 3, "start", {})
            if started.get("kind") != "status" or started.get("payload", {}).get("state") != "STARTING":
                raise RuntimeError(f"MQTT Start did not enter STARTING: {started!r}")

            try:
                payload, frame = ingress.frames.get(timeout=12)
            except queue.Empty:
                if not ingress.errors.empty():
                    raise RuntimeError(f"Runtime ingress harness failed: {ingress.errors.get()}")
                raise TimeoutError("retained QoS 1 MQTT sample did not reach Runtime Data Plane")
            if not ingress.errors.empty():
                raise RuntimeError(f"Runtime ingress harness failed: {ingress.errors.get()}")

            if payload.get("schema_version") != 1 or len(payload.get("items", [])) != 1:
                raise RuntimeError(f"unexpected TELEMETRY_BATCH envelope: {payload!r}")
            item = payload["items"][0]
            expected = {
                "point_id": "ahu.supply_air_temperature",
                "value": 21.75,
                "quality": "GOOD",
                "sequence": 1,
                "source_timestamp_ns": None,
                "status_flags": 0,
            }
            if item != expected:
                raise RuntimeError(f"telemetry item mismatch: expected {expected!r}, got {item!r}")
            if struct.unpack_from(">H", frame, 10)[0] != 3:
                raise RuntimeError("Data Plane frame is not TELEMETRY_BATCH")
            if frame[20:84].split(b"\0", 1)[0].decode() != scope["worker_id"]:
                raise RuntimeError("Data Plane worker_id does not match the provisioned Worker")
            if struct.unpack_from(">Q", frame, 84)[0] != 1:
                raise RuntimeError("Data Plane station generation mismatch")

            attempt = str(uuid.uuid4())
            stopped = request(worker, scope, 4, "stop", {
                "stop_version": 1, "lifecycle_attempt_id": attempt,
            })
            if stopped.get("kind") != "stop_ack" or stopped.get("payload") != {
                "stop_version": 1, "lifecycle_attempt_id": attempt,
            }:
                raise RuntimeError(f"STOP v1 failed after broker integration: {stopped!r}")
            assert worker.stdin is not None
            worker.stdin.close()
            exit_code = worker.wait(timeout=8)
            if exit_code != 0:
                stderr = worker.stderr.read().decode("utf-8", errors="replace") if worker.stderr else ""
                raise RuntimeError(f"Worker did not stop cleanly ({exit_code}): {stderr[-3000:]}")
            worker = None
            print("mqtt_c_worker_broker_integration=passed TLS_hostname_verification QoS1_retained_subscription typed_decode TELEMETRY_BATCH_UDS_ACK STOP_v1")
            return 0
        finally:
            if worker is not None:
                try:
                    if worker.stdin:
                        worker.stdin.close()
                    worker.kill()
                    worker.wait(timeout=3)
                except Exception:
                    pass
            if ingress is not None:
                ingress.close()
            broker.terminate()
            try:
                broker.wait(timeout=5)
            except subprocess.TimeoutExpired:
                broker.kill()
                broker.wait(timeout=3)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(f"mqtt_c_worker_broker_integration=failed: {exc}", file=sys.stderr)
        raise

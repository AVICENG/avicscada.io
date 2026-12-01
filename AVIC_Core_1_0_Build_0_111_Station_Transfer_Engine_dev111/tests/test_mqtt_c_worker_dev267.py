from __future__ import annotations

import os
from pathlib import Path
from datetime import datetime, timedelta, timezone
import shutil
import socket
import subprocess
import threading
import time
from types import SimpleNamespace
from uuid import uuid4

import pytest
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

from avic_core.domain.models import PointQuality
from avic_core.drivers.binding_contracts import MqttPointBinding
from avic_core.drivers.mqtt_c_worker_adapter import MqttCWorkerPointAdapter
from avic_core.drivers.native_worker import NativeDriverWorker, NativeWorkerError

WORKER = os.environ.get("AVIC_MQTT_C_WORKER")


def _worker():
    if not WORKER:
        pytest.skip("AVIC_MQTT_C_WORKER is supplied by the native C build job")
    path = Path(WORKER)
    if not path.is_absolute() or not path.is_file():
        pytest.fail(f"MQTT C Worker binary is missing: {path}")
    return path


def _config(port: int):
    suffix = uuid4().hex[:12]
    return {
        "protocol": "mqtt", "host": "127.0.0.1", "port": port,
        "keepalive": 30, "client_id": f"avic-ci-{suffix}",
        "mqtt_version": "3.1.1", "transport_security": "plaintext-test", "tls_ca_file": None,
        "bindings": [{
            "point_id": "point-ci", "topic": "avic/ci/telemetry",
            "qos": 1, "payload_format": "json", "value_path": "value",
            "scale": 1.0, "offset": 0.0,
        }],
    }


@pytest.mark.parametrize(
    ("host", "security", "ca_file"),
    [
        ("broker.example", "plaintext-test", None),
        ("127.0.0.1", "tls", None),
        ("127.0.0.1", "unknown", None),
    ],
)
def test_mqtt_paho_c_worker_fails_closed_on_unsafe_transport_profile(host, security, ca_file):
    worker = NativeDriverWorker(
        [str(_worker())], installation_id="install-ci",
        project_id="project-ci", station_id="station-ci",
        driver_instance_id="driver-security-negative", generation=1, timeout_seconds=5,
    )
    config = _config(18884)
    config.update({"host": host, "transport_security": security, "tls_ca_file": ca_file})
    with pytest.raises(NativeWorkerError, match="MQTT C Worker accepts"):
        worker.start(config)
    assert worker.diagnostics()["process_alive"] is False


def test_mqtt_paho_c_worker_ipc_handshake_and_shutdown():
    worker = NativeDriverWorker(
        [str(_worker())], installation_id="install-ci",
        project_id="project-ci", station_id="station-ci",
        driver_instance_id="driver-ci", generation=1, timeout_seconds=5,
    )
    try:
        worker.start(_config(18884))
        assert worker.diagnostics()["worker_version"] == "0.1.0"
        status = worker._request("get_status", {})
        assert status.kind == "status"
        assert status.payload["connected"] is False
        response_time = datetime.fromisoformat(status.sent_at.replace("Z", "+00:00"))
        assert abs((datetime.now(timezone.utc) - response_time).total_seconds()) < 5
    finally:
        worker.close()
    assert worker.diagnostics()["process_alive"] is False
    assert worker.diagnostics()["exit_code"] == 0


def test_mqtt_paho_c_worker_negotiates_supervisor_ready_and_keeps_legacy_client():
    from avic_core.drivers.ipc import DriverEnvelope, encode_frame, read_frame

    process = subprocess.Popen(
        [str(_worker())], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, bufsize=0,
    )
    scope = {
        "installation_id": "install-mqtt-ready",
        "project_id": "project-mqtt-ready",
        "station_id": "station-mqtt-ready",
        "driver_instance_id": "driver-mqtt-ready",
        "worker_id": str(uuid4()), "generation": 1,
    }

    def exchange(kind, sequence, payload):
        envelope = DriverEnvelope(
            contract="avic.driver.ipc", version=1, message_id=str(uuid4()),
            kind=kind, **scope, sequence=sequence,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=None, payload=payload,
        )
        process.stdin.write(encode_frame(envelope))
        process.stdin.flush()
        response = read_frame(process.stdout)
        assert response is not None, f"MQTT Worker closed IPC during {kind}"
        return response

    try:
        ready = exchange("initialize", 1, {"handshake_version": 1, "driver_id": "mqtt"})
        assert ready.kind == "ready"
        assert ready.payload == {
            "driver_id": "mqtt",
            "package_version": "0.1.0",
            "ipc_contract_version": "1.0",
            "capabilities": ["point.read", "telemetry.subscribe", "diagnostics.read"],
        }
        heartbeat_id = str(uuid4())
        heartbeat = DriverEnvelope(
            contract="avic.driver.ipc", version=1, message_id=heartbeat_id,
            kind="heartbeat", **scope, sequence=2,
            sent_at=datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
            correlation_id=None, payload={"heartbeat_version": 1, "nonce": "mqtt-heartbeat-1"},
        )
        process.stdin.write(encode_frame(heartbeat))
        process.stdin.flush()
        heartbeat_ack = read_frame(process.stdout)
        assert heartbeat_ack is not None and heartbeat_ack.kind == "heartbeat_ack"
        assert heartbeat_ack.correlation_id == heartbeat_id
        assert heartbeat_ack.payload == {
            "heartbeat_version": 1, "nonce": "mqtt-heartbeat-1",
        }

        invalid_heartbeat = exchange(
            "heartbeat", 3, {"heartbeat_version": 1, "nonce": "not a valid nonce"},
        )
        assert invalid_heartbeat.kind == "error"
        assert invalid_heartbeat.payload["code"] == "INVALID_HEARTBEAT"

        stopped = exchange("shutdown", 4, {})
        assert stopped.kind == "status" and stopped.payload["shutdown"] is True
        process.stdin.close()
        assert process.wait(timeout=5) == 0
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)


@pytest.mark.parametrize(
    ("field", "value"),
    [
        ("mqtt_version", "5.0"),
        ("tls_ca_file", "C:/secrets/ca.pem"),
        ("qos", 3),
        ("port", 65536),
    ],
)
def test_mqtt_paho_c_worker_rejects_unsupported_or_invalid_configuration(field, value):
    worker = NativeDriverWorker(
        [str(_worker())], installation_id="install-ci",
        project_id="project-ci", station_id="station-ci",
        driver_instance_id="driver-negative-ci", generation=1, timeout_seconds=5,
    )
    config = _config(18884)
    if field == "qos":
        config["bindings"][0]["qos"] = value
    else:
        config[field] = value
    with pytest.raises(NativeWorkerError, match="MQTT C Worker accepts"):
        worker.start(config)
    assert worker.diagnostics()["process_alive"] is False


def _start_local_mosquitto(tmp_path, port):
    executable = shutil.which("mosquitto")
    if not executable:
        pytest.fail("mosquitto executable is required for reconnect acceptance")
    config_dir = os.environ.get("AVIC_MQTT_BROKER_CONFIG_DIR")
    if os.name != "nt" and config_dir:
        # Ubuntu's Mosquitto AppArmor profile permits configuration files
        # under /etc/mosquitto, not pytest's private /tmp directories.
        config = Path(config_dir) / f"avic-reconnect-{port}.conf"
    else:
        config = tmp_path / f"mosquitto-{port}.conf"
    log = tmp_path / f"mosquitto-{port}.log"
    config_text = (
        f"listener {port} 127.0.0.1\nallow_anonymous true\npersistence false\n"
    )
    if os.name != "nt" and config_dir:
        subprocess.run(
            ["sudo", "tee", str(config)],
            input=config_text, text=True, check=True,
            stdout=subprocess.DEVNULL,
        )
        subprocess.run(["sudo", "chmod", "644", str(config)], check=True)
    else:
        config.write_text(config_text, encoding="ascii")
        if os.name != "nt":
            config.chmod(0o644)
    stream = log.open("wb")
    process = subprocess.Popen(
        [executable, "-c", str(config), "-v"],
        stdout=stream, stderr=subprocess.STDOUT,
    )
    stream.close()
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if process.poll() is not None:
            pytest.fail(f"Mosquitto exited early with code {process.returncode}; log={log.read_text(encoding='utf-8', errors='replace') if log.exists() else ''}")
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                return process
        except OSError:
            time.sleep(0.1)
    process.terminate()
    process.wait(timeout=3)
    pytest.fail(f"Mosquitto did not start listening; log={log.read_text(encoding='utf-8', errors='replace') if log.exists() else ''}")


@pytest.mark.skipif(
    os.environ.get("AVIC_MQTT_C_BROKER_TEST") != "1",
    reason="Mosquitto reconnect acceptance is enabled only in native integration jobs",
)
def test_mqtt_paho_c_worker_reconnects_and_resubscribes(tmp_path):
    publisher = shutil.which("mosquitto_pub")
    if not publisher:
        pytest.fail("mosquitto_pub is required for reconnect acceptance")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    broker = _start_local_mosquitto(tmp_path, port)
    runtime = _PointRuntime()
    adapter = MqttCWorkerPointAdapter(
        worker_command=[str(_worker())],
        core=SimpleNamespace(point_runtime=runtime),
        driver_instance_id="driver-ci-reconnect",
        config={
            "host": "127.0.0.1", "port": port, "keepalive": 30,
            "client_id": f"avic-ci-{uuid4().hex[:12]}", "protocol": "3.1.1",
        },
        bindings=[
            MqttPointBinding(
                "point-ci", "avic/ci/reconnect", qos=1,
                payload_format="json", value_path="value",
            )
        ],
        installation_id="install-ci", project_id="project-ci",
        station_id="station-ci", generation=1,
    )
    replacement = None
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=2):
            pass
        adapter.start()
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and not adapter.diagnostics()["connected"]:
            time.sleep(0.05)
        assert adapter.diagnostics()["connected"], "initial MQTT connection did not establish"

        broker.terminate()
        broker.wait(timeout=5)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and adapter.diagnostics()["connected"]:
            time.sleep(0.05)
        assert not adapter.diagnostics()["connected"], "connection-loss callback was not observed"

        replacement = _start_local_mosquitto(tmp_path, port)
        deadline = time.monotonic() + 25
        while time.monotonic() < deadline and not adapter.diagnostics()["connected"]:
            time.sleep(0.1)
        assert adapter.diagnostics()["connected"], "Paho automatic reconnect did not restore connection: " + repr(adapter.diagnostics())
        time.sleep(0.5)  # allow the resubscribe request to be acknowledged

        subprocess.run(
            [publisher, "-h", "127.0.0.1", "-p", str(port),
             "-t", "avic/ci/reconnect", "-q", "1", "-m", '{"value":42.5}'],
            check=True, timeout=5, capture_output=True,
        )
        assert runtime.sample_event.wait(8), f"resubscribed topic did not deliver a sample; adapter={adapter.diagnostics()}"
        assert runtime.samples[0][1] == 42.5
    finally:
        adapter.stop()
        for process in (replacement, broker):
            if process is not None and process.poll() is None:
                process.terminate()
                process.wait(timeout=5)


def _create_mqtt_tls_material(tmp_path):
    now = datetime.now(timezone.utc)
    ca_key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    ca_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "AVIC CI Test Root CA")])
    ca_cert = (
        x509.CertificateBuilder()
        .subject_name(ca_name)
        .issuer_name(ca_name)
        .public_key(ca_key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - timedelta(minutes=2))
        .not_valid_after(now + timedelta(days=2))
        .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
        .sign(ca_key, hashes.SHA256())
    )

    server_key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    server_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "localhost")])
    server_cert = (
        x509.CertificateBuilder()
        .subject_name(server_name)
        .issuer_name(ca_cert.subject)
        .public_key(server_key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - timedelta(minutes=2))
        .not_valid_after(now + timedelta(days=2))
        .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
        .add_extension(
            x509.SubjectAlternativeName([x509.DNSName("localhost")]),
            critical=False,
        )
        .add_extension(
            x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]),
            critical=False,
        )
        .sign(ca_key, hashes.SHA256())
    )

    ca_path = tmp_path / "test-ca.pem"
    cert_path = tmp_path / "server-cert.pem"
    key_path = tmp_path / "server-key.pem"
    ca_path.write_bytes(ca_cert.public_bytes(serialization.Encoding.PEM))
    cert_path.write_bytes(server_cert.public_bytes(serialization.Encoding.PEM))
    key_path.write_bytes(server_key.private_bytes(
        serialization.Encoding.PEM,
        serialization.PrivateFormat.TraditionalOpenSSL,
        serialization.NoEncryption(),
    ))
    if os.name != "nt":
        key_path.chmod(0o644)  # Ephemeral CI certificate only; readable by the broker service account.
    return ca_path, cert_path, key_path


def _start_local_mosquitto_tls(tmp_path, port):
    executable = shutil.which("mosquitto")
    if not executable:
        pytest.fail("mosquitto executable is required for MQTT TLS acceptance")
    ca_path, cert_path, key_path = _create_mqtt_tls_material(tmp_path)
    config = tmp_path / f"mosquitto-tls-{port}.conf"
    log = tmp_path / f"mosquitto-tls-{port}.log"
    config.write_text(
        "\\n".join([
            f"listener {port} 127.0.0.1",
            "allow_anonymous true",
            "persistence false",
            'tls_version tlsv1.2',
            f'cafile "{ca_path.as_posix()}"',
            f'certfile "{cert_path.as_posix()}"',
            f'keyfile "{key_path.as_posix()}"',
            "",
        ]),
        encoding="utf-8",
    )
    if os.name != "nt":
        # Mosquitto may run under its dedicated service identity. Pytest's
        # private 0700 temp parents would otherwise hide this test-only config.
        for directory in (tmp_path, *tmp_path.parents):
            if directory == Path("/"):
                break
            if directory == Path("/tmp") or Path("/tmp") in directory.parents:
                directory.chmod(directory.stat().st_mode | 0o755)
        config.chmod(0o644)
    stream = log.open("wb")
    process = subprocess.Popen(
        [executable, "-c", str(config), "-v"],
        stdout=stream, stderr=subprocess.STDOUT,
    )
    stream.close()
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if process.poll() is not None:
            pytest.fail(
                "Mosquitto TLS broker exited early: "
                + (log.read_text(encoding="utf-8", errors="replace") if log.exists() else "")
            )
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                return process, ca_path, log
        except OSError:
            time.sleep(0.1)
    process.terminate()
    process.wait(timeout=3)
    pytest.fail(
        "Mosquitto TLS broker did not start: "
        + (log.read_text(encoding="utf-8", errors="replace") if log.exists() else "")
    )


@pytest.mark.skipif(
    os.environ.get("AVIC_MQTT_C_TLS_TEST") != "1",
    reason="MQTT TLS acceptance runs only in dedicated Linux/Windows native jobs",
)
def test_mqtt_paho_c_worker_tls_ca_and_hostname_verification(tmp_path):
    publisher = shutil.which("mosquitto_pub")
    if not publisher:
        pytest.fail("mosquitto_pub is required for MQTT TLS acceptance")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    broker, ca_path, broker_log = _start_local_mosquitto_tls(tmp_path, port)
    runtime = _PointRuntime()
    adapter = MqttCWorkerPointAdapter(
        worker_command=[str(_worker())],
        core=SimpleNamespace(point_runtime=runtime),
        driver_instance_id="driver-ci-tls",
        config={
            "host": "localhost", "port": port, "keepalive": 30,
            "client_id": f"avic-ci-tls-{uuid4().hex[:12]}",
            "protocol": "3.1.1", "tls_ca_certs": str(ca_path),
        },
        bindings=[MqttPointBinding(
            "point-tls", "avic/ci/tls", qos=1,
            payload_format="json", value_path="value",
        )],
        installation_id="install-ci", project_id="project-ci",
        station_id="station-ci", generation=1,
    )
    bad_adapter = None
    try:
        adapter.start()
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline and not adapter.diagnostics()["connected"]:
            time.sleep(0.05)
        assert adapter.diagnostics()["connected"], (
            "MQTT TLS connection with trusted CA did not establish: "
            + repr(adapter.diagnostics())
            + "; broker_log="
            + (broker_log.read_text(encoding="utf-8", errors="replace") if broker_log.exists() else "")
        )

        subprocess.run(
            [publisher, "-h", "localhost", "-p", str(port), "--cafile", str(ca_path),
             "-t", "avic/ci/tls", "-q", "1", "-m", '{"value":84.25}'],
            check=True, timeout=8, capture_output=True,
        )
        assert runtime.sample_event.wait(8), "TLS MQTT message did not reach Point Runtime"
        assert runtime.samples[0][0:3] == ("point-tls", 84.25, PointQuality.GOOD)

        # The same trusted CA must not permit a hostname mismatch. The server
        # certificate is valid only for DNS:localhost, not 127.0.0.1.
        bad_runtime = _PointRuntime()
        bad_adapter = MqttCWorkerPointAdapter(
            worker_command=[str(_worker())],
            core=SimpleNamespace(point_runtime=bad_runtime),
            driver_instance_id="driver-ci-tls-hostname-negative",
            config={
                "host": "127.0.0.1", "port": port, "keepalive": 30,
                "client_id": f"avic-ci-bad-host-{uuid4().hex[:12]}",
                "protocol": "3.1.1", "tls_ca_certs": str(ca_path),
            },
            bindings=[MqttPointBinding("point-bad-host", "avic/ci/bad-host", qos=1)],
            installation_id="install-ci", project_id="project-ci",
            station_id="station-ci", generation=1,
        )
        bad_adapter.start()
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and "__worker__" not in bad_adapter.diagnostics()["last_errors"]:
            time.sleep(0.05)
        assert not bad_adapter.diagnostics()["connected"]
        assert "__worker__" in bad_adapter.diagnostics()["last_errors"], (
            "TLS hostname mismatch did not produce a worker connection failure"
        )
    finally:
        if bad_adapter is not None:
            bad_adapter.stop()
        adapter.stop()
        if broker.poll() is None:
            broker.terminate()
            broker.wait(timeout=5)


class _PointRuntime:
    def __init__(self):
        self.samples = []
        self.qualities = []
        self.sample_event = threading.Event()

    def publish(self, point_id, value, *, quality, timestamp, source_driver_id):
        self.samples.append((point_id, value, quality, timestamp, source_driver_id))
        self.sample_event.set()
        return SimpleNamespace(timestamp=timestamp, value=value, quality=quality)

    def mark_quality(self, point_id, quality, *, source_driver_id):
        self.qualities.append((point_id, quality, source_driver_id))


@pytest.mark.skipif(
    os.environ.get("AVIC_MQTT_C_BROKER_TEST") != "1",
    reason="Mosquitto round-trip is enabled only in native integration jobs",
)
def test_mqtt_paho_c_worker_mosquitto_to_point_runtime():
    publisher = shutil.which("mosquitto_pub")
    if not publisher:
        pytest.fail("mosquitto_pub is required for MQTT native round-trip")
    runtime = _PointRuntime()
    adapter = MqttCWorkerPointAdapter(
        worker_command=[str(_worker())],
        core=SimpleNamespace(point_runtime=runtime),
        driver_instance_id="driver-ci-point-runtime",
        config={
            "host": "127.0.0.1", "port": 18883, "keepalive": 30,
            "client_id": f"avic-ci-{uuid4().hex[:12]}", "protocol": "3.1.1",
        },
        bindings=[
            MqttPointBinding(
                "point-ci", "avic/ci/telemetry", qos=1,
                payload_format="json", value_path="value",
            )
        ],
        installation_id="install-ci", project_id="project-ci",
        station_id="station-ci", generation=1,
    )
    try:
        with socket.create_connection(("127.0.0.1", 18883), timeout=2):
            pass
        adapter.start()
        deadline = time.monotonic() + 8
        connected = False
        while time.monotonic() < deadline:
            if adapter.diagnostics()["connected"]:
                connected = True
                break
            time.sleep(0.05)
        if not connected:
            broker_log = os.environ.get("AVIC_MQTT_BROKER_LOG")
            detail = Path(broker_log).read_text(encoding="utf-8", errors="replace") if broker_log and Path(broker_log).exists() else "broker log unavailable"
            raise AssertionError("Paho C Worker did not connect to local Mosquitto: " + repr(adapter.diagnostics()) + "; broker_log=" + detail)
        time.sleep(0.25)
        subprocess.run(
            [publisher, "-h", "127.0.0.1", "-p", "18883",
             "-t", "avic/ci/telemetry", "-q", "1", "-m", '{"value":23.75}'],
            check=True, timeout=5, capture_output=True,
        )
        assert runtime.sample_event.wait(8), f"No MQTT sample reached Point Runtime; adapter={adapter.diagnostics()}"
        assert len(runtime.samples) == 1
        point_id, value, quality, timestamp, source = runtime.samples[0]
        assert (point_id, value, quality) == ("point-ci", 23.75, PointQuality.GOOD)
        assert timestamp.tzinfo is not None
        assert source == "driver-ci-point-runtime"
    finally:
        adapter.stop()

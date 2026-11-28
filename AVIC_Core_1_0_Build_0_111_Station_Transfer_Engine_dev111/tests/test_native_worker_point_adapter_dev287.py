from __future__ import annotations

from types import SimpleNamespace

from avic_core.domain.models import PointQuality
from avic_core.drivers.native_worker_point_adapter import NativeWorkerPointAdapter
from avic_core.drivers import native_worker_point_adapter as adapter_module
from avic_core.drivers.native_worker import NativeWorkerError


class FakeRuntime:
    def __init__(self):
        self.values = {}
        self.qualities = {}

    def publish(self, point_id, value, *, quality, source_driver_id):
        self.values[point_id] = value
        self.qualities[point_id] = quality
        return SimpleNamespace(value=value, quality=quality)

    def mark_quality(self, point_id, quality, *, source_driver_id):
        self.qualities[point_id] = quality
        return SimpleNamespace(value=self.values.get(point_id), quality=quality)


class FakeWorker:
    instances = []

    def __init__(self, command, **kwargs):
        self.command = command
        self.identity = kwargs
        self.started = False
        self.alive = False
        self.closed = False
        self.reads = []
        self.fail_read = False
        self.instances.append(self)

    def start(self, config):
        self.config = config
        self.started = True
        self.alive = True

    def diagnostics(self):
        return {"started": self.started, "process_alive": self.alive}

    def read(self, request):
        self.reads.append(request)
        if self.fail_read:
            raise NativeWorkerError("Modbus transport read failed")
        return {"transport_ok": True, "result": {"values": [100, 200]}}

    def close(self):
        self.closed = True
        self.started = False
        self.alive = False


def build_adapter(monkeypatch):
    FakeWorker.instances = []
    monkeypatch.setattr(adapter_module, "NativeDriverWorker", FakeWorker)
    runtime = FakeRuntime()
    core = SimpleNamespace(point_runtime=runtime)
    adapter = NativeWorkerPointAdapter(
        worker_command=["/opt/avic/avic-modbus-c-worker"],
        core=core,
        driver_instance_id="driver-modbus-1",
        protocol="modbus-tcp",
        config={"host": "192.0.2.10", "port": 502, "unit_id": 7, "timeout": 1.0},
        bindings=[
            {"point_id": "p0", "function": 3, "address": 10, "count": 1, "data_type": "uint16"},
            {"point_id": "p1", "function": 3, "address": 11, "count": 1, "data_type": "uint16"},
        ],
        installation_id="install-1",
        project_id="project-1",
        station_id="station-1",
        generation=1,
    )
    return adapter, runtime


def test_native_modbus_adapter_batches_reads_and_publishes_good(monkeypatch):
    adapter, runtime = build_adapter(monkeypatch)
    result = adapter.poll_once()

    assert result["polled"] == 2
    assert result["success_count"] == 2
    assert runtime.values == {"p0": 100.0, "p1": 200.0}
    assert runtime.qualities == {"p0": PointQuality.GOOD, "p1": PointQuality.GOOD}
    assert len(FakeWorker.instances) == 1
    assert len(FakeWorker.instances[0].reads) == 1
    assert FakeWorker.instances[0].reads[0]["protocol"] == "modbus-tcp"


def test_device_transport_error_does_not_restart_live_worker(monkeypatch):
    adapter, runtime = build_adapter(monkeypatch)
    worker = FakeWorker.instances[0]
    worker.fail_read = True

    result = adapter.poll_once()

    assert result["failure_count"] == 2
    assert runtime.qualities == {
        "p0": PointQuality.BAD_COMMUNICATION,
        "p1": PointQuality.BAD_COMMUNICATION,
    }
    assert len(FakeWorker.instances) == 1
    assert worker.alive is True
    assert worker.closed is False


def test_dead_worker_is_reaped_before_new_generation_starts(monkeypatch):
    adapter, _ = build_adapter(monkeypatch)
    previous = FakeWorker.instances[0]
    previous.alive = False
    previous.started = False

    assert adapter._ensure_worker_available() is True

    replacement = FakeWorker.instances[1]
    assert previous.closed is True
    assert replacement.started is True
    assert replacement.identity["generation"] == 2
    assert adapter.diagnostics()["recovery"]["worker_generation"] == 2


def test_one_rtu_bus_worker_isolates_unit_ids_without_releasing_serial_bus(monkeypatch):
    FakeWorker.instances = []

    class MultiSlaveWorker(FakeWorker):
        def read(self, request):
            self.reads.append(request)
            if request["unit_id"] == 1:
                raise NativeWorkerError("Modbus RTU Unit ID 1 did not respond")
            return {"transport_ok": True, "result": {"values": [222]}}

    monkeypatch.setattr(adapter_module, "NativeDriverWorker", MultiSlaveWorker)
    runtime = FakeRuntime()
    core = SimpleNamespace(point_runtime=runtime)
    adapter = NativeWorkerPointAdapter(
        worker_command=["/opt/avic/avic-modbus-c-worker"],
        core=core,
        driver_instance_id="driver-rtu-bus-1",
        protocol="modbus-rtu",
        config={
            "serial_port": "/dev/ttyUSB0", "baud_rate": 9600,
            "parity": "N", "data_bits": 8, "stop_bits": 1,
            "unit_id": 1, "unit_ids": [1, 2], "timeout": 0.5,
        },
        bindings=[
            {"point_id": "slave-1-temp", "unit_id": 1, "function": 3,
             "address": 10, "count": 1, "data_type": "uint16"},
            {"point_id": "slave-2-temp", "unit_id": 2, "function": 3,
             "address": 10, "count": 1, "data_type": "uint16"},
        ],
        installation_id="install-1",
        project_id="project-1",
        station_id="station-1",
        generation=1,
    )

    result = adapter.poll_once()
    worker = MultiSlaveWorker.instances[0]

    assert result["polled"] == 2
    assert result["failure_count"] == 1
    assert runtime.qualities["slave-1-temp"] == PointQuality.BAD_COMMUNICATION
    assert runtime.values["slave-2-temp"] == 222.0
    assert runtime.qualities["slave-2-temp"] == PointQuality.GOOD
    assert [item["unit_id"] for item in worker.reads] == [1, 2]
    assert worker.alive is True
    assert worker.closed is False
    assert len(MultiSlaveWorker.instances) == 1
    assert worker.config["unit_ids"] == [1, 2]

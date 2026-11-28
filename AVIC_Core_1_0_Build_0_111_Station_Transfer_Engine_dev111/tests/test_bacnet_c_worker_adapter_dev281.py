from __future__ import annotations

import pytest

import avic_core.drivers.bacnet_c_worker_adapter as bacnet_adapter_module

from avic_core.domain.models import Device, Point, PointQuality
from avic_core.drivers.bacnet_c_worker_adapter import (
    BacnetCWorkerConfigurationError,
    BacnetCWorkerPointAdapter,
)
from avic_core.ui import create_ui_app


class FakeWorker:
    instances = []

    def __init__(self, command, **scope):
        self.command, self.scope = command, scope
        self.config = None
        self.reads = []
        self.status_flags = {}
        self.status_flag_errors = set()
        self.closed = False
        self.dead = False
        self.fail_next_read = False
        self.raise_next_read = False
        self.values = {
            1: {"value_type": "real", "value": 22.5, "raw_hex": "4441b40000"},
            2: {"value_type": "boolean", "value": True, "raw_hex": "11"},
            3: {"value_type": "character_string", "value": "AHU supply", "raw_hex": "730041"},
        }
        self.instances.append(self)

    def start(self, config):
        self.config = dict(config)

    def read(self, request):
        self.reads.append(dict(request))
        if self.fail_next_read:
            self.fail_next_read = False
            self.dead = True
            raise RuntimeError("simulated worker process crash")
        if self.raise_next_read:
            self.raise_next_read = False
            raise RuntimeError("simulated BACnet protocol error")
        if self.dead:
            raise RuntimeError("simulated dead worker")
        instance = request["object_instance"]
        if request["property_id"] == 111:
            if instance in self.status_flag_errors:
                raise TimeoutError("simulated Status_Flags read failure")
            return {"typed_value": {
                "value_type": "bit_string",
                "value": self.status_flags.get(instance, [False, False, False, False]),
                "raw_hex": "8200",
            }}
        return {"typed_value": self.values[instance]}

    def close(self):
        self.closed = True

    def diagnostics(self):
        alive = not self.closed and not self.dead
        return {"started": alive, "process_alive": alive, "reader_failed": not alive}


def _setup(tmp_path, count=2):
    FakeWorker.instances = []
    app = create_ui_app(data_dir=str(tmp_path))
    project = app.state.project_station.create_project("BACnet C Worker adapter tests")
    station = app.state.project_station.create_station(project["id"], "BACnet station")
    app.state.test_station_id = station["id"]
    driver = app.state.driver_manager.create_instance(
        station["id"], "bacnet-ip", "BACnet C test driver", {}
    )
    device = Device(
        name="BACnet device", station_id=station["id"], protocol="bacnet/ip",
        address="192.0.2.40:47808", driver_instance_id=driver["id"],
    )
    app.state.core.repository.save(device)
    points = []
    for index in range(count):
        point = Point(
            name=f"AI {index}", device_id=device.id,
            data_type="binary-input" if index == 1 else "analog-input",
            native_identity=f"bacnet:ai:{index}", source_ref=f"bacnet://ai/{index}",
            value=None, quality=PointQuality.UNCERTAIN,
        )
        app.state.core.repository.save(point)
        points.append(point)
    return app, points, driver["id"]


def _binding(point, instance, **extra):
    return {
        "point_id": point.id, "address": ("192.0.2.40", 47808),
        "device_instance": 1234, "object_type": 0, "object_instance": instance,
        "property_id": 85, "scale": 1.0, "offset": 0.0, **extra,
    }


def _adapter(app, driver_id, bindings):
    adapter = BacnetCWorkerPointAdapter(
        worker_command=["/not-executed/fake-bacnet-worker"], core=app.state.core,
        driver_instance_id=driver_id, bindings=bindings,
        installation_id="install-test", project_id="project-test",
        station_id=app.state.test_station_id, generation=7,
        worker_factory=FakeWorker,
    )
    for worker in FakeWorker.instances:
        worker.values = {
            1: {"value_type": "real", "value": 22.5, "raw_hex": "4441b40000"},
            2: {"value_type": "boolean", "value": True, "raw_hex": "11"},
            3: {"value_type": "character_string", "value": "AHU supply", "raw_hex": "730041"},
        }
    return adapter


def test_c_worker_reads_only_bound_properties_and_publishes_typed_values_uncertain(tmp_path):
    app, points, driver_id = _setup(tmp_path)
    adapter = _adapter(app, driver_id, [
        _binding(points[0], 1, scale=0.1),
        _binding(points[1], 2, object_type=3),
    ])

    result = adapter.poll_once()

    assert result["polled"] == 2
    assert [row["quality"] for row in result["results"]] == ["GOOD", "GOOD"]
    assert app.state.core.point_runtime.read(points[0].id).value == pytest.approx(2.25)
    assert app.state.core.point_runtime.read(points[1].id).value is True
    assert len(FakeWorker.instances) == 1
    worker = FakeWorker.instances[0]
    assert worker.config["protocol"] == "bacnet-ip"
    assert worker.config["host"] == "192.0.2.40"
    assert worker.config["port"] == 47808
    assert 1 <= worker.config["local_port"] <= 65535
    assert worker.config["device_instance"] == 1234
    assert worker.config["timeout_ms"] == 3000
    assert [request["object_instance"] for request in worker.reads] == [1, 1, 2, 2]
    assert [request["property_id"] for request in worker.reads] == [85, 111, 85, 111]

    adapter.close()
    assert worker.closed
    app.state.core.close()


def test_c_worker_restarts_once_with_generation_fencing_after_process_failure(tmp_path):
    app, points, driver_id = _setup(tmp_path, 1)
    adapter = _adapter(app, driver_id, [_binding(points[0], 1)])
    original = FakeWorker.instances[0]
    original.fail_next_read = True

    result = adapter.poll_once()

    assert result["results"][0]["ok"] is True
    assert result["results"][0]["quality"] == "GOOD"
    assert original.closed is True
    assert len(FakeWorker.instances) == 2
    replacement = FakeWorker.instances[1]
    assert replacement.scope["generation"] == 8
    assert adapter.diagnostics()["worker_generations"]["192.0.2.40:47808/1234"] == 8
    assert adapter.diagnostics()["restart_attempts"]["192.0.2.40:47808/1234"] == 0
    adapter.close()
    app.state.core.close()


def test_c_worker_restart_attempts_are_bounded_and_generation_is_monotonic(tmp_path, monkeypatch):
    app, points, driver_id = _setup(tmp_path, 1)
    adapter = _adapter(app, driver_id, [_binding(points[0], 1)])
    clock = [100.0]
    monkeypatch.setattr(bacnet_adapter_module.time, "monotonic", lambda: clock[0])
    monkeypatch.setattr(bacnet_adapter_module.time, "sleep", lambda _delay: None)
    key = ("192.0.2.40", 47808, 1234)

    for expected_generation in (8, 9, 10):
        replacement = adapter._recover_worker(key)
        assert replacement.scope["generation"] == expected_generation
        assert adapter._worker_generations[key] == expected_generation
        clock[0] = adapter._restart_not_before[key]

    with pytest.raises(RuntimeError, match="restart limit reached"):
        adapter._recover_worker(key)
    assert adapter._restart_attempts[key] == 3
    assert adapter._worker_generations[key] == 10
    adapter.close()
    app.state.core.close()


def test_bacnet_protocol_error_does_not_restart_a_live_worker(tmp_path):
    app, points, driver_id = _setup(tmp_path, 1)
    adapter = _adapter(app, driver_id, [_binding(points[0], 1)])
    worker = FakeWorker.instances[0]
    worker.raise_next_read = True

    result = adapter.poll_once()

    assert result["results"][0]["ok"] is False
    assert len(FakeWorker.instances) == 1
    assert worker.closed is False
    adapter.close()
    app.state.core.close()


def test_c_worker_groups_separate_devices_and_endpoints(tmp_path):
    app, points, driver_id = _setup(tmp_path)
    adapter = _adapter(app, driver_id, [
        _binding(points[0], 1),
        {**_binding(points[1], 2), "device_instance": 5678},
    ])

    assert len(FakeWorker.instances) == 2
    assert {worker.config["device_instance"] for worker in FakeWorker.instances} == {1234, 5678}
    assert len({worker.config["local_port"] for worker in FakeWorker.instances}) == 2
    adapter.close()
    app.state.core.close()


def test_c_worker_rejects_array_index_before_starting_worker(tmp_path):
    app, points, driver_id = _setup(tmp_path, 1)
    with pytest.raises(BacnetCWorkerConfigurationError, match="array_index"):
        _adapter(app, driver_id, [_binding(points[0], 1, array_index=0)])
    assert FakeWorker.instances == []
    app.state.core.close()


def test_c_worker_rejects_malformed_typed_value_and_marks_bad_communication(tmp_path):
    app, points, driver_id = _setup(tmp_path, 1)
    adapter = _adapter(app, driver_id, [_binding(points[0], 1)])
    FakeWorker.instances[0].values[1] = {
        "value_type": "boolean", "value": 1, "raw_hex": "11",
    }

    result = adapter.poll_once()

    assert result["results"][0]["ok"] is False
    assert result["results"][0]["quality"] == "BAD_COMMUNICATION"
    adapter.close()
    app.state.core.close()

def test_c_worker_status_flags_map_quality_and_forward_in_alarm(tmp_path):
    app, points, driver_id = _setup(tmp_path, 1)
    adapter = _adapter(app, driver_id, [_binding(points[0], 1)])
    worker = FakeWorker.instances[0]

    worker.status_flags[1] = [True, False, False, False]
    first = adapter.poll_once()["results"][0]
    assert first["quality"] == "GOOD" and first["in_alarm"] is True
    alarm = app.state.core.alarms.get_alarm_by_key(
        app.state.test_station_id, points[0].id, "bacnet.in_alarm"
    )
    assert alarm.state.value == "ACTIVE"
    assert alarm.metadata["status_flags"] == [True, False, False, False]

    worker.status_flags[1] = [False, False, True, False]
    second = adapter.poll_once()["results"][0]
    assert second["quality"] == "UNCERTAIN" and second["in_alarm"] is False
    alarm = app.state.core.alarms.get_alarm_by_key(
        app.state.test_station_id, points[0].id, "bacnet.in_alarm"
    )
    assert alarm.state.value == "RETURNED_TO_NORMAL"

    worker.status_flags[1] = [False, True, False, False]
    assert adapter.poll_once()["results"][0]["quality"] == "BAD_COMMUNICATION"
    worker.status_flags[1] = [False, False, False, True]
    assert adapter.poll_once()["results"][0]["quality"] == "DISABLED"

    adapter.close()
    app.state.core.close()


def test_c_worker_status_flag_failure_keeps_sample_uncertain(tmp_path):
    app, points, driver_id = _setup(tmp_path, 1)
    adapter = _adapter(app, driver_id, [_binding(points[0], 1)])
    FakeWorker.instances[0].status_flag_errors.add(1)

    result = adapter.poll_once()["results"][0]

    assert result["ok"] is True
    assert result["quality"] == "UNCERTAIN"
    assert result["in_alarm"] is None
    assert points[0].id in adapter.diagnostics()["status_flag_errors"]
    adapter.close()
    app.state.core.close()



def test_c_worker_restart_is_withheld_when_previous_process_may_still_be_alive(tmp_path, monkeypatch):
    app, points, driver_id = _setup(tmp_path, 1)
    adapter = _adapter(app, driver_id, [_binding(points[0], 1)])
    worker = FakeWorker.instances[0]
    key = ("192.0.2.40", 47808, 1234)
    monkeypatch.setattr(bacnet_adapter_module.time, "sleep", lambda _delay: None)
    original_close = worker.close
    original_diagnostics = worker.diagnostics
    worker.close = lambda: (_ for _ in ()).throw(RuntimeError("simulated close failure"))
    worker.diagnostics = lambda: {
        "started": True, "process_alive": True, "reader_failed": True,
    }

    with pytest.raises(RuntimeError, match="restart withheld"):
        adapter._recover_worker(key)

    assert len(FakeWorker.instances) == 1
    assert adapter._worker_generations[key] == 7
    assert adapter._restart_attempts[key] == 0

    worker.close = original_close
    worker.diagnostics = original_diagnostics
    adapter.close()
    app.state.core.close()


def test_c_worker_failed_start_retains_unconfirmed_orphan_process(tmp_path):
    app, points, driver_id = _setup(tmp_path, 1)
    adapter = _adapter(app, driver_id, [_binding(points[0], 1)])

    class OrphanWorker(FakeWorker):
        def start(self, config):
            self.config = dict(config)
            raise RuntimeError("simulated startup failure")

        def close(self):
            raise RuntimeError("simulated termination failure")

        def diagnostics(self):
            return {"started": False, "process_alive": True, "reader_failed": True}

    adapter._worker_factory = OrphanWorker
    key = ("192.0.2.40", 47808, 1234)
    with pytest.raises(RuntimeError, match="restart withheld"):
        adapter._spawn_worker(key, 8)

    assert len(adapter._orphaned_workers) == 1
    orphan = adapter._orphaned_workers[0]
    assert orphan.diagnostics()["process_alive"] is True

    # Simulate the OS process finally exiting; the adapter must then be closable.
    orphan.close = lambda: setattr(orphan, "closed", True)
    orphan.diagnostics = lambda: {
        "started": False, "process_alive": False, "reader_failed": True,
    }
    adapter.close()
    app.state.core.close()

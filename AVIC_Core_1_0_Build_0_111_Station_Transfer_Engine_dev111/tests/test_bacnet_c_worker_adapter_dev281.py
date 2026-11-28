from __future__ import annotations

import pytest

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
        self.closed = False
        self.instances.append(self)

    def start(self, config):
        self.config = dict(config)

    def read(self, request):
        self.reads.append(dict(request))
        return {"typed_value": self.values[request["object_instance"]]}

    def close(self):
        self.closed = True

    def diagnostics(self):
        return {"started": not self.closed, "process_alive": not self.closed}


def _setup(tmp_path, count=2):
    FakeWorker.instances = []
    app = create_ui_app(data_dir=str(tmp_path))
    project = app.state.project_station.create_project("BACnet C Worker adapter tests")
    station = app.state.project_station.create_station(project["id"], "BACnet station")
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
            name=f"AI {index}", device_id=device.id, data_type="analog-input",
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
        station_id="station-test", generation=7,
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
        _binding(points[1], 2),
    ])

    result = adapter.poll_once()

    assert result["polled"] == 2
    assert [row["quality"] for row in result["results"]] == ["UNCERTAIN", "UNCERTAIN"]
    assert app.state.core.point_runtime.read(points[0].id).value == pytest.approx(2.25)
    assert app.state.core.point_runtime.read(points[1].id).value is True
    assert len(FakeWorker.instances) == 1
    worker = FakeWorker.instances[0]
    assert worker.config == {
        "protocol": "bacnet-ip", "host": "192.0.2.40", "port": 47808,
        "device_instance": 1234, "timeout_ms": 3000,
    }
    assert [request["object_instance"] for request in worker.reads] == [1, 2]
    assert all(request["property_id"] == 85 for request in worker.reads)

    adapter.close()
    assert worker.closed
    app.state.core.close()


def test_c_worker_groups_separate_devices_and_endpoints(tmp_path):
    app, points, driver_id = _setup(tmp_path)
    adapter = _adapter(app, driver_id, [
        _binding(points[0], 1),
        {**_binding(points[1], 2), "device_instance": 5678},
    ])

    assert len(FakeWorker.instances) == 2
    assert {worker.config["device_instance"] for worker in FakeWorker.instances} == {1234, 5678}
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

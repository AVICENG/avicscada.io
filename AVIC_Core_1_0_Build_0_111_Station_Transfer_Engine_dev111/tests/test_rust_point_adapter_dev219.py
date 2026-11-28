from __future__ import annotations

from types import SimpleNamespace

import pytest

from avic_core.drivers import rust_point_adapter as module


class FakeWorker:
    def __init__(self, *args, **kwargs):
        self.requests = []
        self.config = None
        self.closed = False
    def start(self, config):
        self.config = config
    def read(self, request):
        self.requests.append(request)
        protocol = request["protocol"]
        if protocol == "modbus-tcp":
            return {"result": {"values": [100]}}
        if protocol == "bacnet-ip":
            return {"result": {
                "device": {"device_instance": request["device_instance"]},
                "objects": [{
                    "object_type_name": "AnalogInput", "object_instance": 2,
                    "present_value": 21.5, "status_flags": [False, False, False, False],
                }],
            }}
        if protocol == "knxnet-ip":
            return {"result": {"value": 22.25}}
        raise AssertionError(protocol)
    def diagnostics(self):
        return {"process_alive": True}
    def close(self):
        self.closed = True


class FakeRuntime:
    def __init__(self):
        self.published = []
        self.bad = []
    def publish(self, point_id, value, *, quality, source_driver_id):
        self.published.append((point_id, value, quality, source_driver_id))
        return SimpleNamespace(value=value, quality=quality)
    def mark_quality(self, point_id, quality, *, source_driver_id):
        self.bad.append((point_id, quality, source_driver_id))
        return SimpleNamespace(value=None, quality=quality)


class FakeCore:
    def __init__(self):
        self.point_runtime = FakeRuntime()


@pytest.fixture
def fake_worker(monkeypatch):
    worker = FakeWorker()
    monkeypatch.setattr(module, "RustDriverWorker", lambda *a, **kw: worker)
    return worker


def make_adapter(core, protocol, config, bindings):
    return module.RustDriverPointAdapter(
        worker_command=["C:/fake/avic-driver-worker.exe"], core=core,
        driver_instance_id="00000000-0000-0000-0000-000000000001",
        protocol=protocol, config=config, bindings=bindings,
        installation_id="install-1", project_id="project-1", station_id="station-1",
    )


def test_rust_modbus_worker_decodes_and_publishes_through_point_runtime(fake_worker):
    core = FakeCore()
    adapter = make_adapter(core, "modbus-tcp",
        {"host": "192.0.2.10", "port": 502, "unit_id": 1, "timeout": 2.0},
        [{"point_id": "point-1", "function": 3, "address": 100,
          "count": 1, "data_type": "uint16", "scale": 0.1, "offset": 0.0}],
    )
    result = adapter.poll_once()
    assert result["success_count"] == 1
    assert core.point_runtime.published[0][0:2] == ("point-1", 10.0)
    assert fake_worker.requests[0]["function"] == 3


def test_rust_bacnet_batches_by_device_and_maps_object_identity(fake_worker):
    core = FakeCore()
    adapter = make_adapter(core, "bacnet-ip",
        {"timeout": 3.0, "local_address": "192.0.2.10", "udp_port": 47808},
        [
            {"point_id": "point-1", "address": ("192.0.2.20", 47808),
             "device_instance": 1234, "object_type": 0, "object_instance": 2,
             "property_id": 85, "array_index": None, "scale": 1.0, "offset": 0.0},
            {"point_id": "point-2", "address": ("192.0.2.20", 47808),
             "device_instance": 1234, "object_type": 0, "object_instance": 2,
             "property_id": 85, "array_index": None, "scale": 2.0, "offset": 1.0},
        ],
    )
    result = adapter.poll_once()
    assert result["success_count"] == 2
    assert len(fake_worker.requests) == 1
    assert [row[1] for row in core.point_runtime.published] == [21.5, 44.0]


def test_rust_knx_maps_group_address_and_dpt(fake_worker):
    core = FakeCore()
    adapter = make_adapter(core, "knxnet-ip",
        {"gateway_host": "192.0.2.30", "gateway_port": 3671,
         "local_host": "192.0.2.31", "local_port": 0, "timeout": 1.0},
        [{"point_id": "point-1", "group_address": 0x0A03, "datapoint_type": "9.001"}],
    )
    result = adapter.poll_once()
    assert result["success_count"] == 1
    assert fake_worker.requests[0]["group_address"] == "1/2/3"
    assert fake_worker.requests[0]["dpt"] == "9.001"
    assert core.point_runtime.published[0][1] == 22.25


def test_rust_bacnet_rejects_unsupported_property_before_publish(fake_worker):
    core = FakeCore()
    adapter = make_adapter(core, "bacnet-ip",
        {"timeout": 3.0, "local_address": "192.0.2.10", "udp_port": 47808},
        [{"point_id": "point-1", "address": ("192.0.2.20", 47808),
          "device_instance": 1234, "object_type": 0, "object_instance": 2,
          "property_id": 77, "array_index": None, "scale": 1.0, "offset": 0.0}],
    )
    result = adapter.poll_once()
    assert result["failure_count"] == 1
    assert core.point_runtime.published == []
    assert core.point_runtime.bad[0][0] == "point-1"


def test_rust_bacnet_status_fault_is_published_with_bad_quality(fake_worker):
    from avic_core.domain.models import PointQuality
    fake_worker.read = lambda request: {"result": {
        "device": {"device_instance": request["device_instance"]},
        "objects": [{
            "object_type_name": "AnalogInput", "object_instance": 2,
            "present_value": 21.5, "status_flags": [False, True, False, False],
        }],
    }}
    core = FakeCore()
    adapter = make_adapter(core, "bacnet-ip",
        {"timeout": 3.0, "local_address": "192.0.2.10", "udp_port": 47808},
        [{"point_id": "point-1", "address": ("192.0.2.20", 47808),
          "device_instance": 1234, "object_type": 0, "object_instance": 2,
          "property_id": 85, "array_index": None, "scale": 1.0, "offset": 0.0}],
    )
    adapter.poll_once()
    assert core.point_runtime.published[0][2] == PointQuality.BAD_COMMUNICATION


def test_rust_bacnet_out_of_service_maps_to_disabled_quality(fake_worker):
    from avic_core.domain.models import PointQuality
    fake_worker.read = lambda request: {"result": {
        "device": {"device_instance": request["device_instance"]},
        "objects": [{
            "object_type_name": "AnalogInput", "object_instance": 2,
            "present_value": 21.5, "status_flags": [False, False, False, True],
        }],
    }}
    core = FakeCore()
    adapter = make_adapter(core, "bacnet-ip",
        {"timeout": 3.0, "local_address": "192.0.2.10", "udp_port": 47808},
        [{"point_id": "point-1", "address": ("192.0.2.20", 47808),
          "device_instance": 1234, "object_type": 0, "object_instance": 2,
          "property_id": 85, "array_index": None, "scale": 1.0, "offset": 0.0}],
    )
    adapter.poll_once()
    assert core.point_runtime.published[0][2] == PointQuality.DISABLED


def test_rust_knx_formats_ipv6_gateway_and_local_bind(fake_worker):
    core = FakeCore()
    adapter = make_adapter(core, "knxnet-ip",
        {"gateway_host": "2001:db8::20", "gateway_port": 3671,
         "local_host": "2001:db8::10", "local_port": 0, "timeout": 1.0},
        [{"point_id": "point-1", "group_address": 0x0A03, "datapoint_type": "9.001"}],
    )
    adapter.poll_once()
    assert fake_worker.requests[0]["gateway"] == "[2001:db8::20]:3671"
    assert fake_worker.requests[0]["local_bind"] == "[2001:db8::10]:0"


def test_rust_adapter_close_marks_owned_points_stale(fake_worker):
    from avic_core.domain.models import PointQuality
    core = FakeCore()
    adapter = make_adapter(core, "modbus-tcp",
        {"host": "192.0.2.10", "port": 502, "unit_id": 1, "timeout": 2.0},
        [{"point_id": "point-1", "function": 3, "address": 100,
          "count": 1, "data_type": "uint16"}],
    )
    adapter.close()
    assert core.point_runtime.bad[0][0:2] == ("point-1", PointQuality.STALE)
    assert fake_worker.closed is True


def test_rust_adapter_restarts_dead_worker_with_new_generation(monkeypatch):
    core = FakeCore()
    workers = []
    class SequencedWorker(FakeWorker):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            self.generation = kwargs["generation"]
            self.alive = True
            workers.append(self)
        def diagnostics(self):
            return {"process_alive": self.alive, "started": self.alive}

    monkeypatch.setattr(module, "RustDriverWorker", SequencedWorker)
    adapter = make_adapter(
        core, "modbus-tcp",
        {"host": "192.0.2.10", "port": 502, "unit_id": 1, "timeout": 2.0},
        [{"point_id": "point-1", "function": 3, "address": 100,
          "count": 1, "data_type": "uint16"}],
    )
    assert len(workers) == 1
    clock = {"now": 10.0}
    monkeypatch.setattr(module.time, "monotonic", lambda: clock["now"])
    workers[0].alive = False
    first = adapter.poll_once()
    assert first["failure_count"] == 1
    assert len(workers) == 1
    assert adapter._next_restart_at == 10.25
    clock["now"] = 10.25
    result = adapter.poll_once()
    assert result["success_count"] == 1
    assert len(workers) == 2
    assert workers[1].generation == workers[0].generation + 1
    assert adapter.diagnostics()["recovery"]["restart_count"] == 1
    assert core.point_runtime.published[-1][0:2] == ("point-1", 100.0)
    adapter.close()


def test_modbus_worker_recovery_is_bounded_and_generation_fenced(monkeypatch):
    core = FakeCore()
    workers = []

    class FailingRestartWorker(FakeWorker):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            self.generation = kwargs["generation"]
            self.alive = True
            self.started = False
            workers.append(self)

        def start(self, config):
            if len(workers) == 1:
                self.started = True
                self.alive = True
                return
            self.started = False
            self.alive = False
            raise RuntimeError("simulated spawn failure")

        def diagnostics(self):
            return {
                "process_alive": self.alive,
                "started": self.started,
                "reader_failed": False,
            }

        def close(self):
            self.closed = True
            self.alive = False
            self.started = False

    monkeypatch.setattr(module, "RustDriverWorker", FailingRestartWorker)
    adapter = make_adapter(
        core, "modbus-tcp",
        {"host": "192.0.2.10", "port": 502, "unit_id": 1, "timeout": 2.0},
        [{"point_id": "point-1", "function": 3, "address": 100,
          "count": 1, "data_type": "uint16"}],
    )
    workers[0].alive = False
    workers[0].started = False
    clock = {"now": 100.0}
    monkeypatch.setattr(module.time, "monotonic", lambda: clock["now"])

    # Wait 250 ms before spawn attempt 1, then 500 ms and 1 s after failures.
    adapter.poll_once()
    assert adapter.diagnostics()["recovery"]["restart_attempts"] == 0
    assert adapter._next_restart_at == 100.25
    clock["now"] = 100.25
    adapter.poll_once()
    assert adapter.diagnostics()["recovery"]["restart_attempts"] == 1
    assert adapter._next_restart_at == 100.75
    clock["now"] = 100.75
    adapter.poll_once()
    assert adapter.diagnostics()["recovery"]["restart_attempts"] == 2
    assert adapter._next_restart_at == 101.75
    clock["now"] = 101.75
    adapter.poll_once()
    diagnostics = adapter.diagnostics()["recovery"]
    assert diagnostics["restart_attempts"] == 3
    assert diagnostics["restart_max_attempts"] == 3
    assert diagnostics["restart_exhausted"] is True
    assert diagnostics["worker_generation"] == 4
    assert [worker.generation for worker in workers] == [1, 2, 3, 4]

    # Exhaustion is fail-closed: no fourth spawn is attempted.
    adapter.poll_once()
    assert len(workers) == 4
    adapter.close()


def test_modbus_worker_restarts_when_ipc_reader_is_fenced_even_if_process_is_alive(monkeypatch):
    core = FakeCore()
    workers = []

    class FencedWorker(FakeWorker):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            self.generation = kwargs["generation"]
            self.alive = True
            self.started = True
            self.reader_failed = len(workers) == 0
            workers.append(self)

        def diagnostics(self):
            return {
                "process_alive": self.alive,
                "started": self.started,
                "reader_failed": self.reader_failed,
            }

        def close(self):
            self.closed = True
            self.alive = False
            self.started = False

    monkeypatch.setattr(module, "RustDriverWorker", FencedWorker)
    adapter = make_adapter(
        core, "modbus-tcp",
        {"host": "192.0.2.10", "port": 502, "unit_id": 1, "timeout": 2.0},
        [{"point_id": "point-1", "function": 3, "address": 100,
          "count": 1, "data_type": "uint16"}],
    )
    clock = {"now": 200.0}
    monkeypatch.setattr(module.time, "monotonic", lambda: clock["now"])
    first = adapter.poll_once()
    assert first["failure_count"] == 1
    assert len(workers) == 1
    assert adapter._next_restart_at == 200.25
    clock["now"] = 200.25
    result = adapter.poll_once()
    assert result["success_count"] == 1
    assert len(workers) == 2
    assert workers[0].closed is True
    assert workers[1].generation == workers[0].generation + 1
    assert adapter.diagnostics()["recovery"]["restart_count"] == 1
    adapter.close()

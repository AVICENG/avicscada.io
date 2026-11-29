from __future__ import annotations

import time

import pytest

from avic_core.drivers.bacnet_c_worker_inspector import BacnetCWorkerInspector


class FakeWorker:
    instances = []

    def __init__(self, command, **scope):
        self.command = command
        self.scope = scope
        self.config = None
        self.requests = []
        self.closed = False
        self.instances.append(self)

    def start(self, config):
        self.config = dict(config)

    def read(self, request):
        self.requests.append(dict(request))
        obj_type = request["object_type"]
        obj_inst = request["object_instance"]
        prop = request["property_id"]
        index = request.get("array_index")
        values = {
            (8, 1234, 77, None): ("character_string", "AHU Controller"),
            (8, 1234, 120, None): ("unsigned", 91),
            (8, 1234, 121, None): ("character_string", "Trend Control Systems"),
            (8, 1234, 70, None): ("character_string", "IQ3"),
            (8, 1234, 44, None): ("character_string", "v4.2"),
            (8, 1234, 76, 0): ("unsigned", 2),
            (8, 1234, 76, 1): ("object_identifier", {"object_type": 0, "object_instance": 1}),
            (8, 1234, 76, 2): ("object_identifier", {"object_type": 3, "object_instance": 2}),
            (0, 1, 77, None): ("character_string", "Supply Air Temperature"),
            (0, 1, 28, None): ("character_string", "AHU supply temperature"),
            (0, 1, 85, None): ("real", 21.5),
            (0, 1, 117, None): ("enumerated", 62),
            (0, 1, 111, None): ("bit_string", [False, False, False, False]),
            (0, 1, 103, None): ("enumerated", 0),
            (0, 1, 81, None): ("boolean", False),
            (3, 2, 77, None): ("character_string", "Fan Status"),
            (3, 2, 28, None): ("character_string", "Fan run feedback"),
            (3, 2, 85, None): ("boolean", True),
            (3, 2, 117, None): ("enumerated", 95),
            (3, 2, 111, None): ("bit_string", [False, False, False, False]),
            (3, 2, 103, None): ("enumerated", 0),
            (3, 2, 81, None): ("boolean", False),
        }
        kind, value = values[(obj_type, obj_inst, prop, index)]
        return {"typed_value": {"value_type": kind, "value": value}}

    def close(self):
        self.closed = True


def make_inspector(**overrides):
    args = {
        "worker_command": ["/absolute/test/bacnet-worker"],
        "installation_id": "test-installation",
        "interface_name": "Ethernet",
        "interface_ipv4": "192.0.2.2",
        "target_ipv4": "192.0.2.10",
        "udp_port": 47808,
        "device_instance": 1234,
        "timeout_seconds": 1.0,
        "max_objects": 16,
        "worker_factory": FakeWorker,
        "request_interval_seconds": 0,
    }
    args.update(overrides)
    return BacnetCWorkerInspector(**args)


def test_inspector_reads_identity_object_list_and_catalog_without_writes():
    FakeWorker.instances.clear()
    result = make_inspector().inspect()
    worker = FakeWorker.instances[-1]

    assert result["device_identity"]["vendor_id"] == 91
    assert result["device_identity"]["model_name"] == "IQ3"
    assert result["object_count"] == 2
    assert result["objects"][0]["native_identity"] == "bacnet:object:0:1"
    assert result["point_snapshots"][0]["properties"]["present_value"]["value"] == 21.5
    assert result["point_snapshots"][0]["quality"] == "good"
    assert result["point_snapshots"][1]["properties"]["present_value"]["value"] is True
    assert worker.config["host"] == "192.0.2.10"
    assert worker.config["interface_name"] == "Ethernet"
    assert worker.config["interface_ipv4"] == "192.0.2.2"
    assert any(req.get("array_index") == 0 for req in worker.requests)
    assert any(req.get("array_index") == 2 for req in worker.requests)
    assert worker.closed is True


def test_inspector_rejects_object_list_over_limit_and_still_closes_worker():
    class ExcessiveWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 76 and request.get("array_index") == 0:
                return {"typed_value": {"value_type": "unsigned", "value": 100}}
            return super().read(request)

    inspector = make_inspector(worker_factory=ExcessiveWorker, max_objects=4)
    with pytest.raises(ValueError, match="excessive"):
        inspector.inspect()
    assert ExcessiveWorker.instances[-1].closed is True


def test_inspector_rejects_invalid_inputs_before_worker_creation():
    FakeWorker.instances.clear()
    with pytest.raises(ValueError, match="IPv4"):
        make_inspector(target_ipv4="bad")
    with pytest.raises(ValueError, match="max_objects"):
        make_inspector(max_objects=0)
    assert FakeWorker.instances == []


def test_inspector_rejects_malformed_object_identifier():
    class MalformedWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 76 and request.get("array_index") == 1:
                return {"typed_value": {"value_type": "object_identifier", "value": {"object_type": 0}}}
            return super().read(request)

    inspector = make_inspector(worker_factory=MalformedWorker)
    with pytest.raises(ValueError, match="Object_List item"):
        inspector.inspect()
    assert MalformedWorker.instances[-1].closed is True

def test_read_points_once_uses_c_worker_and_status_flags_quality():
    FakeWorker.instances.clear()
    results = make_inspector().read_points([
        {"point_id": "point-1", "object_type": 0, "object_instance": 1, "unit": "°C"},
        {"point_id": "point-2", "object_type": 3, "object_instance": 2, "unit": ""},
    ])
    worker = FakeWorker.instances[-1]
    assert results[0]["ok"] is True
    assert results[0]["value"] == 21.5
    assert results[0]["unit"] == "°C"
    assert results[0]["quality"] == "GOOD"
    assert results[1]["value"] is True
    assert results[1]["quality"] == "GOOD"
    assert len(worker.requests) == 8
    assert worker.closed is True


def test_read_points_once_downgrades_quality_when_status_flags_cannot_be_read():
    class MissingFlagsWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 111:
                raise RuntimeError("unsupported")
            return super().read(request)

    results = make_inspector(worker_factory=MissingFlagsWorker).read_points([
        {"point_id": "point-1", "object_type": 0, "object_instance": 1},
    ])
    assert results[0]["ok"] is True
    assert results[0]["quality"] == "UNCERTAIN"


def test_read_points_once_rejects_duplicate_ids_and_more_than_40_points():
    inspector = make_inspector()
    with pytest.raises(ValueError, match="unique"):
        inspector.read_points([
            {"point_id": "same", "object_type": 0, "object_instance": 1},
            {"point_id": "same", "object_type": 0, "object_instance": 2},
        ])
    with pytest.raises(ValueError, match="1..40"):
        inspector.read_points([
            {"point_id": f"p-{i}", "object_type": 0, "object_instance": i}
            for i in range(41)
        ])

def test_read_points_once_never_marks_bacnet_null_present_value_good():
    class NullPresentValueWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 85:
                return {"typed_value": {"value_type": "null", "value": None}}
            return super().read(request)

    results = make_inspector(worker_factory=NullPresentValueWorker).read_points([
        {"point_id": "point-1", "object_type": 0, "object_instance": 1},
    ])
    assert results[0]["ok"] is True
    assert results[0]["value"] is None
    assert results[0]["quality"] == "UNCERTAIN"


def test_read_points_once_downgrades_quality_when_reliability_is_missing_or_faulted():
    class FaultedReliabilityWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 103:
                return {"typed_value": {"value_type": "enumerated", "value": 7}}
            return super().read(request)

    results = make_inspector(worker_factory=FaultedReliabilityWorker).read_points([
        {"point_id": "point-1", "object_type": 0, "object_instance": 1},
    ])
    assert results[0]["ok"] is True
    assert results[0]["quality"] == "UNCERTAIN"

    class MissingReliabilityWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 103:
                raise RuntimeError("unsupported")
            return super().read(request)

    results = make_inspector(worker_factory=MissingReliabilityWorker).read_points([
        {"point_id": "point-1", "object_type": 0, "object_instance": 1},
    ])
    assert results[0]["ok"] is True
    assert results[0]["quality"] == "UNCERTAIN"


def test_inspector_returns_explicit_partial_snapshot_at_operation_deadline():
    class SlowWorker(FakeWorker):
        def read(self, request):
            time.sleep(0.04)
            return super().read(request)

    inspector = make_inspector(
        worker_factory=SlowWorker,
        operation_timeout_seconds=0.1,
    )
    result = inspector.inspect()
    assert result["read_only"] is True
    assert result["complete"] is False
    assert result["timed_out"] is True
    assert result["object_count"] == 0
    assert result["warnings"]
    assert SlowWorker.instances[-1].closed is True


def test_point_batch_stops_at_operation_deadline_and_marks_remaining_points_lost():
    class SlowWorker(FakeWorker):
        def read(self, request):
            time.sleep(0.04)
            return super().read(request)

    results = make_inspector(
        worker_factory=SlowWorker,
        operation_timeout_seconds=0.1,
    ).read_points([
        {"point_id": "point-1", "object_type": 0, "object_instance": 1},
        {"point_id": "point-2", "object_type": 0, "object_instance": 2},
    ])
    assert len(results) == 2
    assert results[0]["quality"] == "UNCERTAIN"
    assert results[1]["ok"] is False
    assert results[1]["quality"] == "COMM_LOST"
    assert "deadline exceeded" in results[1]["error"]


def test_inspector_rejects_invalid_operation_timeout_before_worker_creation():
    FakeWorker.instances.clear()
    with pytest.raises(ValueError, match="operation timeout"):
        make_inspector(operation_timeout_seconds=0)
    assert FakeWorker.instances == []


def test_inspection_snapshot_does_not_mark_faulted_reliability_good():
    class FaultedReliabilityWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 103:
                return {"typed_value": {"value_type": "enumerated", "value": 7}}
            return super().read(request)

    result = make_inspector(worker_factory=FaultedReliabilityWorker).inspect()
    assert result["complete"] is True
    assert result["point_snapshots"][0]["quality"] == "unreliable"


def test_inspection_snapshot_does_not_mark_missing_reliability_good():
    class MissingReliabilityWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 103:
                raise RuntimeError("unsupported")
            return super().read(request)

    result = make_inspector(worker_factory=MissingReliabilityWorker).inspect()
    assert result["complete"] is True
    assert result["point_snapshots"][0]["quality"] == "uncertain"


def test_inspection_snapshot_does_not_mark_malformed_status_flags_good():
    class MalformedFlagsWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 111:
                return {"typed_value": {"value_type": "bit_string", "value": [False, False]}}
            return super().read(request)

    result = make_inspector(worker_factory=MalformedFlagsWorker).inspect()
    assert result["complete"] is True
    assert result["point_snapshots"][0]["quality"] == "uncertain"

@pytest.mark.parametrize(
    ("status_flags", "expected_quality"),
    [
        ([True, False, False, False], "good"),
        ([False, True, False, False], "bad_communication"),
        ([False, False, True, False], "uncertain"),
        ([False, False, False, True], "disabled"),
    ],
)
def test_inspection_snapshot_status_flags_match_point_read_quality(
    status_flags, expected_quality
):
    class StatusFlagsWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 111:
                return {"typed_value": {"value_type": "bit_string", "value": status_flags}}
            return super().read(request)

    result = make_inspector(worker_factory=StatusFlagsWorker).inspect()
    assert result["complete"] is True
    assert result["point_snapshots"][0]["quality"] == expected_quality

def test_read_points_rejects_boolean_false_as_reliability_enum_zero():
    class MalformedReliabilityWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 103:
                return {"typed_value": {"value_type": "boolean", "value": False}}
            return super().read(request)

    result = make_inspector(worker_factory=MalformedReliabilityWorker).read_points([
        {"point_id": "point-1", "object_type": 0, "object_instance": 1},
    ])
    assert result[0]["ok"] is True
    assert result[0]["quality"] == "UNCERTAIN"


def test_inspection_snapshot_rejects_boolean_false_as_reliability_enum_zero():
    class MalformedReliabilityWorker(FakeWorker):
        def read(self, request):
            if request["property_id"] == 103:
                return {"typed_value": {"value_type": "boolean", "value": False}}
            return super().read(request)

    result = make_inspector(worker_factory=MalformedReliabilityWorker).inspect()
    assert result["complete"] is True
    assert result["point_snapshots"][0]["quality"] == "uncertain"

